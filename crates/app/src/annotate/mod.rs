//! Annotation tools on the frozen selection: live GPUI canvas + tiny-skia bake.
//!
//! Coordinates are selection-local logical pixels. `bake` maps them onto the
//! cropped physical bitmap (`scale` = physical px per logical px). Mosaic is a
//! real block average, not a blur.

use std::{ops::Range, sync::Arc};

pub use snapit_store::{ArrowPath, ArrowStyle};
use snapit_store::{AnnotationConfig, AnnotationStyle, AnnotationTool};

mod arrow;
use arrow::*;
mod mosaic;
pub(crate) use mosaic::{MosaicCache, MosaicSource};
mod paint;
mod raster;
#[cfg(test)]
mod tests;

pub use paint::draft_text_bounds_for_range;
pub(crate) use paint::{
    paint_arrow_path_preview, paint_arrow_style_preview, paint_layer, paint_layer_zoomed_clipped,
};
pub use raster::{bake, bake_hdr};
pub(crate) use raster::{bake_strip, shift_shapes};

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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tool {
    #[default]
    Rect,
    Arrow,
    Line,
    Pen,
    Mosaic,
    Text,
    Step,
}

impl Tool {
    pub fn key(self) -> AnnotationTool {
        match self {
            Self::Rect => AnnotationTool::Rect,
            Self::Arrow => AnnotationTool::Arrow,
            Self::Line => AnnotationTool::Line,
            Self::Pen => AnnotationTool::Pen,
            Self::Mosaic => AnnotationTool::Mosaic,
            Self::Text => AnnotationTool::Text,
            Self::Step => AnnotationTool::Step,
        }
    }

    pub fn from_key(tool: AnnotationTool) -> Self {
        match tool {
            AnnotationTool::Rect => Self::Rect,
            AnnotationTool::Arrow => Self::Arrow,
            AnnotationTool::Line => Self::Line,
            AnnotationTool::Pen => Self::Pen,
            AnnotationTool::Mosaic => Self::Mosaic,
            AnnotationTool::Text => Self::Text,
            AnnotationTool::Step => Self::Step,
        }
    }

    pub fn uses_color(self) -> bool {
        self.key().uses_color()
    }

    pub fn size_range(self) -> (u32, u32) {
        self.key().size_range()
    }

    /// Index into the per-tool slider states; matches `AnnotationTool::ALL`.
    pub fn style_index(self) -> usize {
        match self {
            Self::Rect => 0,
            Self::Arrow => 1,
            Self::Line => 2,
            Self::Pen => 3,
            Self::Mosaic => 4,
            Self::Text => 5,
            Self::Step => 6,
        }
    }
}

/// A per-shape snapshot. `size` is a line width for strokes, a font size for
/// text, a circle radius for steps and a block size for mosaic.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Style {
    pub color: u32,
    pub size: f32,
}

impl Style {
    fn from_config(style: AnnotationStyle) -> Self {
        Self {
            color: style.color,
            size: style.size as f32,
        }
    }
}

impl Default for Style {
    fn default() -> Self {
        Self::from_config(AnnotationTool::Rect.default_style())
    }
}

/// Grab points on a picked annotation. Rectangles and mosaic blocks expose the
/// eight box handles; lines expose their two endpoints; arrows also expose a
/// midpoint bend handle or individual bend waypoints.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handle {
    NorthWest,
    North,
    NorthEast,
    East,
    SouthEast,
    South,
    SouthWest,
    West,
    Start,
    End,
    Midpoint,
    Bend(usize),
}

impl Handle {
    pub fn is_bend(self) -> bool {
        matches!(self, Self::Midpoint | Self::Bend(_))
    }
}

const MAX_HANDLES: usize = 16;

/// The grab points of one shape, in a fixed buffer. Hit-testing and painting
/// ask for these on every pointer move and every frame without heap allocation.
pub struct Handles {
    items: [(Handle, [f32; 2]); MAX_HANDLES],
    len: usize,
}

impl Handles {
    const fn new() -> Self {
        Self {
            items: [(Handle::NorthWest, [0.0, 0.0]); MAX_HANDLES],
            len: 0,
        }
    }

    fn push(&mut self, handle: Handle, at: [f32; 2]) {
        if let Some(slot) = self.items.get_mut(self.len) {
            *slot = (handle, at);
            self.len += 1;
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn iter(&self) -> impl Iterator<Item = &(Handle, [f32; 2])> {
        self.items[..self.len].iter()
    }
}

impl IntoIterator for Handles {
    type Item = (Handle, [f32; 2]);
    type IntoIter = std::iter::Take<std::array::IntoIter<(Handle, [f32; 2]), MAX_HANDLES>>;

    fn into_iter(self) -> Self::IntoIter {
        IntoIterator::into_iter(self.items).take(self.len)
    }
}

/// What a pointer press on an annotation landed on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditStart {
    /// Nothing was hit; the pick was cleared.
    None,
    /// The picked shape now follows the pointer.
    Shape,
    /// A resize handle of the picked shape is being dragged.
    Handle,
}

#[derive(Clone, Debug)]
pub enum Shape {
    Rect {
        from: [f32; 2],
        to: [f32; 2],
        style: Style,
    },
    Arrow {
        from: [f32; 2],
        to: [f32; 2],
        bends: Vec<[f32; 2]>,
        arrow_style: ArrowStyle,
        arrow_path: ArrowPath,
        style: Style,
    },
    Line {
        from: [f32; 2],
        to: [f32; 2],
        style: Style,
    },
    Pen {
        points: Vec<[f32; 2]>,
        style: Style,
    },
    Mosaic {
        from: [f32; 2],
        to: [f32; 2],
        style: Style,
    },
    Text {
        at: [f32; 2],
        text: String,
        style: Style,
    },
    Step {
        at: [f32; 2],
        number: u32,
        style: Style,
    },
}

impl Shape {
    fn is_meaningful(&self) -> bool {
        match self {
            Self::Rect { from, to, .. } | Self::Mosaic { from, to, .. } => {
                let (w, h) = span(*from, *to);
                w >= MIN_SPAN && h >= MIN_SPAN
            }
            Self::Arrow {
                from,
                to,
                bends,
                arrow_path,
                ..
            } => {
                if bends.is_empty() {
                    length(*from, *to) >= MIN_SPAN * 2.0
                } else {
                    polyline_length(&arrow_spine_points(*from, bends, *to, *arrow_path))
                        >= MIN_SPAN * 2.0
                }
            }
            Self::Line { from, to, .. } => length(*from, *to) >= MIN_SPAN * 2.0,
            Self::Pen { points, .. } => !points.is_empty(),
            Self::Text { text, .. } => !text.is_empty(),
            Self::Step { .. } => true,
        }
    }

    fn tool(&self) -> Tool {
        match self {
            Self::Rect { .. } => Tool::Rect,
            Self::Arrow { .. } => Tool::Arrow,
            Self::Line { .. } => Tool::Line,
            Self::Pen { .. } => Tool::Pen,
            Self::Mosaic { .. } => Tool::Mosaic,
            Self::Text { .. } => Tool::Text,
            Self::Step { .. } => Tool::Step,
        }
    }

    fn style(&self) -> Style {
        match self {
            Self::Rect { style, .. }
            | Self::Arrow { style, .. }
            | Self::Line { style, .. }
            | Self::Pen { style, .. }
            | Self::Mosaic { style, .. }
            | Self::Text { style, .. }
            | Self::Step { style, .. } => *style,
        }
    }

    fn style_mut(&mut self) -> &mut Style {
        match self {
            Self::Rect { style, .. }
            | Self::Arrow { style, .. }
            | Self::Line { style, .. }
            | Self::Pen { style, .. }
            | Self::Mosaic { style, .. }
            | Self::Text { style, .. }
            | Self::Step { style, .. } => style,
        }
    }

    /// Painted extents without the selection padding; used to keep a dragged
    /// shape inside the captured region.
    pub(crate) fn extents(&self) -> (f32, f32, f32, f32) {
        match self {
            Self::Rect { from, to, .. }
            | Self::Line { from, to, .. }
            | Self::Mosaic { from, to, .. } => aabb(*from, *to),
            Self::Arrow {
                from,
                to,
                bends,
                arrow_path,
                ..
            } => {
                if bends.is_empty() {
                    aabb(*from, *to)
                } else {
                    let spine = arrow_spine_points(*from, bends, *to, *arrow_path);
                    points_aabb(&spine)
                }
            }
            Self::Pen { points, .. } => points_aabb(points),
            Self::Text { at, text, style } => {
                let ems: f32 = text
                    .chars()
                    .map(|c| if c.is_ascii() { 0.6 } else { 1.0 })
                    .sum();
                (
                    at[0],
                    at[1],
                    (ems * style.size).max(style.size),
                    style.size * 1.3,
                )
            }
            Self::Step { at, style, .. } => (
                at[0] - style.size,
                at[1] - style.size,
                style.size * 2.0,
                style.size * 2.0,
            ),
        }
    }

    pub(crate) fn shift(&mut self, dx: f32, dy: f32) {
        match self {
            Self::Rect { from, to, .. }
            | Self::Line { from, to, .. }
            | Self::Mosaic { from, to, .. } => {
                from[0] += dx;
                from[1] += dy;
                to[0] += dx;
                to[1] += dy;
            }
            Self::Arrow {
                from, to, bends, ..
            } => {
                from[0] += dx;
                from[1] += dy;
                to[0] += dx;
                to[1] += dy;
                for pt in bends {
                    pt[0] += dx;
                    pt[1] += dy;
                }
            }
            Self::Pen { points, .. } => {
                for p in points {
                    p[0] += dx;
                    p[1] += dy;
                }
            }
            Self::Text { at, .. } | Self::Step { at, .. } => {
                at[0] += dx;
                at[1] += dy;
            }
        }
    }

    pub(crate) fn intersects(&self, clip: [f32; 4]) -> bool {
        let (x, y, w, h) = self.bounds();
        let pad = self.style().size.max(4.0);
        x - pad < clip[2] && x + w + pad > clip[0] && y - pad < clip[3] && y + h + pad > clip[1]
    }

    /// Grab points this shape exposes; empty for pen strokes and the tools
    /// whose geometry is a single anchor (text, step).
    pub fn handles(&self) -> Handles {
        let mut handles = Handles::new();
        match self {
            Self::Rect { from, to, .. } | Self::Mosaic { from, to, .. } => {
                let (x, y, w, h) = aabb(*from, *to);
                let (cx, cy) = (x + w / 2.0, y + h / 2.0);
                let (rx, by) = (x + w, y + h);
                handles.push(Handle::NorthWest, [x, y]);
                handles.push(Handle::North, [cx, y]);
                handles.push(Handle::NorthEast, [rx, y]);
                handles.push(Handle::East, [rx, cy]);
                handles.push(Handle::SouthEast, [rx, by]);
                handles.push(Handle::South, [cx, by]);
                handles.push(Handle::SouthWest, [x, by]);
                handles.push(Handle::West, [x, cy]);
            }
            Self::Arrow {
                from, to, bends, ..
            } => {
                handles.push(Handle::Start, *from);
                if bends.is_empty() {
                    handles.push(
                        Handle::Midpoint,
                        [(from[0] + to[0]) * 0.5, (from[1] + to[1]) * 0.5],
                    );
                } else {
                    for (ix, pt) in bends.iter().enumerate() {
                        handles.push(Handle::Bend(ix), *pt);
                    }
                }
                handles.push(Handle::End, *to);
            }
            Self::Line { from, to, .. } => {
                handles.push(Handle::Start, *from);
                handles.push(Handle::End, *to);
            }
            _ => {}
        }
        handles
    }

    /// Whether a picked shape gets the blue bounding box. Tools whose own
    /// silhouette already reads as "selected" skip it: strokes and lines have
    /// grab handles on their corners/endpoints, a filled mosaic block is its
    /// own rectangle, and a numbered badge sits under the style panel. Pen
    /// strokes and text are irregular, so they keep the frame.
    pub(super) fn shows_bounds_outline(&self) -> bool {
        matches!(self, Self::Pen { .. } | Self::Text { .. })
    }

    fn handle_at(&self, x: f32, y: f32) -> Option<Handle> {
        self.handles()
            .iter()
            .find(|(_, at)| length(*at, [x, y]) <= HANDLE_HIT)
            .map(|(handle, _)| *handle)
    }

    /// Move one handle to `(x, y)`. Box handles keep the opposite side fixed
    /// and stop at `MIN_SPAN`, so a rectangle never collapses into a line.
    fn drag_handle(&mut self, handle: Handle, x: f32, y: f32) {
        match self {
            Self::Rect { from, to, .. } | Self::Mosaic { from, to, .. } => {
                let (bx, by, w, h) = aabb(*from, *to);
                let (mut left, mut top, mut right, mut bottom) = (bx, by, bx + w, by + h);
                let min = MIN_SPAN;
                match handle {
                    Handle::NorthWest => {
                        left = x.min(right - min);
                        top = y.min(bottom - min);
                    }
                    Handle::North => top = y.min(bottom - min),
                    Handle::NorthEast => {
                        right = x.max(left + min);
                        top = y.min(bottom - min);
                    }
                    Handle::East => right = x.max(left + min),
                    Handle::SouthEast => {
                        right = x.max(left + min);
                        bottom = y.max(top + min);
                    }
                    Handle::South => bottom = y.max(top + min),
                    Handle::SouthWest => {
                        left = x.min(right - min);
                        bottom = y.max(top + min);
                    }
                    Handle::West => left = x.min(right - min),
                    Handle::Start | Handle::End | Handle::Midpoint | Handle::Bend(_) => {}
                }
                *from = [left, top];
                *to = [right, bottom];
            }
            Self::Arrow {
                from, to, bends, ..
            } => match handle {
                Handle::Start => *from = [x, y],
                Handle::End => *to = [x, y],
                Handle::Midpoint => {
                    if point_to_segment(x, y, *from, *to) <= BEND_SNAP_STRAIGHT {
                        bends.clear();
                    } else {
                        bends.clear();
                        bends.push([x, y]);
                    }
                }
                Handle::Bend(ix) => {
                    if bends.len() == 1 && point_to_segment(x, y, *from, *to) <= BEND_SNAP_STRAIGHT
                    {
                        bends.clear();
                    } else if let Some(slot) = bends.get_mut(ix) {
                        *slot = [x, y];
                    }
                }
                _ => {}
            },
            Self::Line { from, to, .. } => match handle {
                Handle::Start => *from = [x, y],
                Handle::End => *to = [x, y],
                _ => {}
            },
            _ => {}
        }
    }

    /// Selection-local bounding box, padded so the highlight is visible.
    pub(super) fn bounds(&self) -> (f32, f32, f32, f32) {
        match self {
            Self::Rect {
                from, to, style, ..
            }
            | Self::Line {
                from, to, style, ..
            }
            | Self::Mosaic { from, to, style } => {
                let (x, y, w, h) = aabb(*from, *to);
                let pad = style.size.max(4.0) / 2.0 + 4.0;
                (x - pad, y - pad, w + pad * 2.0, h + pad * 2.0)
            }
            Self::Arrow {
                from,
                to,
                bends,
                arrow_path,
                style,
                ..
            } => {
                let (x, y, w, h) = if bends.is_empty() {
                    aabb(*from, *to)
                } else {
                    points_aabb(&arrow_spine_points(*from, bends, *to, *arrow_path))
                };
                // The head's wings extend well past the stroke at large sizes.
                let pad = arrow_head(style.size) * 0.56 + style.size / 2.0 + 4.0;
                (x - pad, y - pad, w + pad * 2.0, h + pad * 2.0)
            }
            Self::Pen { points, style } => {
                let (mut x0, mut y0, mut x1, mut y1) = match points.first() {
                    Some(p) => (p[0], p[1], p[0], p[1]),
                    None => return (0.0, 0.0, 0.0, 0.0),
                };
                for p in points {
                    x0 = x0.min(p[0]);
                    y0 = y0.min(p[1]);
                    x1 = x1.max(p[0]);
                    y1 = y1.max(p[1]);
                }
                let pad = style.size / 2.0 + 4.0;
                (x0 - pad, y0 - pad, x1 - x0 + pad * 2.0, y1 - y0 + pad * 2.0)
            }
            Self::Text { at, text, style } => {
                // Full-width (CJK) glyphs take about one em, ASCII about 0.6.
                let ems: f32 = text
                    .chars()
                    .map(|c| if c.is_ascii() { 0.6 } else { 1.0 })
                    .sum();
                let width = ems * style.size;
                (
                    at[0] - 4.0,
                    at[1] - 4.0,
                    width.max(style.size) + 8.0,
                    style.size * 1.3 + 8.0,
                )
            }
            Self::Step { at, style, .. } => {
                let r = style.size;
                (
                    at[0] - r - 4.0,
                    at[1] - r - 4.0,
                    r * 2.0 + 8.0,
                    r * 2.0 + 8.0,
                )
            }
        }
    }

    fn hits(&self, x: f32, y: f32) -> bool {
        match self {
            Self::Rect { from, to, style } => {
                // A rect is a hollow outline: only its four edges are pickable,
                // so clicking the empty middle deselects instead.
                let (bx, by, w, h) = aabb(*from, *to);
                let slack = (style.size / 2.0 + HIT_SLACK).max(8.0);
                let corners = [[bx, by], [bx + w, by], [bx + w, by + h], [bx, by + h]];
                corners.iter().enumerate().any(|(ix, start)| {
                    point_to_segment(x, y, *start, corners[(ix + 1) % 4]) <= slack
                })
            }
            Self::Mosaic { from, to, style } => {
                let (bx, by, w, h) = aabb(*from, *to);
                let slack = (style.size / 2.0 + HIT_SLACK).max(8.0);
                (bx - slack..=bx + w + slack).contains(&x)
                    && (by - slack..=by + h + slack).contains(&y)
            }
            Self::Arrow {
                from,
                to,
                bends,
                arrow_style,
                arrow_path,
                style,
            } => {
                let straight = [*from, *to];
                let curved;
                let spine: &[[f32; 2]] = if bends.is_empty() {
                    &straight
                } else {
                    curved = arrow_spine_points(*from, bends, *to, *arrow_path);
                    &curved
                };
                let body_slack = match arrow_style {
                    ArrowStyle::Tapered => style.size * 0.65 + HIT_SLACK,
                    _ => style.size / 2.0 + HIT_SLACK,
                };
                if spine
                    .windows(2)
                    .any(|pair| point_to_segment(x, y, pair[0], pair[1]) <= body_slack)
                {
                    return true;
                }
                let total_len = polyline_length(spine);
                if total_len < MIN_SPAN {
                    return false;
                }
                let head_cap = match arrow_style {
                    ArrowStyle::Double | ArrowStyle::HollowDouble => total_len * 0.45,
                    _ => total_len * 0.8,
                };
                let head_len = match arrow_style {
                    ArrowStyle::Tapered => (arrow_head(style.size) * 1.15).min(head_cap),
                    ArrowStyle::Barbed => (arrow_head(style.size) * 1.1).min(head_cap),
                    _ => arrow_head(style.size).min(head_cap),
                };
                let end_head = spine_end_head(spine, head_len);
                match arrow_style {
                    ArrowStyle::Classic
                    | ArrowStyle::Hollow
                    | ArrowStyle::Barbed
                    | ArrowStyle::Dashed
                    | ArrowStyle::Tapered => end_head.is_some_and(|(tip, head)| {
                        point_in_triangle([x, y], tip, head[0], head[1])
                    }),
                    ArrowStyle::Dot => {
                        let r = dot_anchor_radius(style.size) + HIT_SLACK;
                        length(spine[0], [x, y]) <= r
                            || end_head.is_some_and(|(tip, head)| {
                                point_in_triangle([x, y], tip, head[0], head[1])
                            })
                    }
                    ArrowStyle::Open => {
                        let slack = style.size / 2.0 + HIT_SLACK;
                        end_head.is_some_and(|(tip, head)| {
                            point_to_segment(x, y, tip, head[0]) <= slack
                                || point_to_segment(x, y, tip, head[1]) <= slack
                        })
                    }
                    ArrowStyle::Double | ArrowStyle::HollowDouble => {
                        end_head.is_some_and(|(tip, head)| {
                            point_in_triangle([x, y], tip, head[0], head[1])
                        }) || spine_start_head(spine, head_len).is_some_and(|(tip, head)| {
                            point_in_triangle([x, y], tip, head[0], head[1])
                        })
                    }
                }
            }
            Self::Line { from, to, style } => {
                point_to_segment(x, y, *from, *to) <= style.size / 2.0 + HIT_SLACK
            }
            Self::Pen { points, style } => {
                let slack = style.size / 2.0 + HIT_SLACK;
                points
                    .windows(2)
                    .any(|pair| point_to_segment(x, y, pair[0], pair[1]) <= slack)
                    || points.first().is_some_and(|p| length(*p, [x, y]) <= slack)
            }
            Self::Text { .. } | Self::Step { .. } => {
                let (bx, by, w, h) = self.bounds();
                (bx..=bx + w).contains(&x) && (by..=by + h).contains(&y)
            }
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Layer {
    tool: Tool,
    /// Copy-on-write: the canvas clones the whole layer on every painted frame
    /// and the undo history holds one reference per edit, so both are refcount
    /// bumps here and pay for a copy only when a shape actually changes.
    pub(super) shapes: Arc<Vec<Shape>>,
    pub(super) draft: Option<Shape>,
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
    pub(super) selected: Option<usize>,
    /// The text annotation being re-edited. It stays in `shapes` as the
    /// pre-edit copy but is hidden from painting until the draft is committed.
    editing: Option<usize>,
    /// In-flight move/resize of the picked shape.
    shift: Option<ShapeShift>,
    /// Pre-edit copies of `shapes`, newest last, so every geometry and text
    /// edit can be undone instead of only the last new annotation.
    history: Vec<Arc<Vec<Shape>>>,
    /// The shape whose style is being edited right now. A palette click or a
    /// slider drag emits one change per pixel, and each of those must not cost
    /// its own undo step: the run shares the snapshot taken by its first edit.
    style_run: Option<usize>,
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
    pub(super) fn shows_pick(&self) -> bool {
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

    /// Restyle the picked shape, or change the remembered default for the
    /// active tool. Existing shapes keep the style they were created with.
    pub fn set_color(&mut self, color: u32) {
        if !self.active_tool().uses_color() {
            return;
        }
        let color = color & 0x00FF_FFFF;
        if self.selected.is_some() {
            if self.style().color == color {
                return;
            }
            self.push_style_undo();
            if let Some(shape) = self.selected_mut() {
                shape.style_mut().color = color;
            }
        } else {
            let key = self.tool.key();
            let mut style = self.defaults.get(key);
            style.color = color;
            self.defaults.set(key, style);
        }
    }

    pub fn set_size(&mut self, size: f32) {
        let (min, max) = self.size_range();
        let clamped = size.round().clamp(min as f32, max as f32);
        if self.selected.is_some() {
            if self.style().size == clamped {
                return;
            }
            self.push_style_undo();
            if let Some(shape) = self.selected_mut() {
                shape.style_mut().size = clamped;
            }
        } else {
            let key = self.tool.key();
            let mut style = self.defaults.get(key);
            style.size = clamped as u32;
            self.defaults.set(key, style);
        }
    }

    pub fn arrow_style(&self) -> ArrowStyle {
        match self.selected.and_then(|ix| self.shapes.get(ix)) {
            Some(Shape::Arrow { arrow_style, .. }) => *arrow_style,
            _ => self.defaults.arrow_style,
        }
    }

    pub fn set_arrow_style(&mut self, arrow_style: ArrowStyle) {
        if let Some(ix) = self.selected {
            if let Some(Shape::Arrow {
                arrow_style: current,
                ..
            }) = self.shapes.get(ix)
            {
                if *current == arrow_style {
                    return;
                }
                self.push_style_undo();
                if let Some(Shape::Arrow {
                    arrow_style: slot, ..
                }) = self.selected_mut()
                {
                    *slot = arrow_style;
                }
            }
        } else {
            self.defaults.arrow_style = arrow_style;
        }
    }

    pub fn arrow_path(&self) -> ArrowPath {
        match self.selected.and_then(|ix| self.shapes.get(ix)) {
            Some(Shape::Arrow { arrow_path, .. }) => *arrow_path,
            _ => self.defaults.arrow_path,
        }
    }

    pub fn set_arrow_path(&mut self, arrow_path: ArrowPath) {
        if let Some(ix) = self.selected {
            if let Some(Shape::Arrow {
                arrow_path: current,
                ..
            }) = self.shapes.get(ix)
            {
                if *current == arrow_path {
                    return;
                }
                self.push_style_undo();
                if let Some(Shape::Arrow {
                    arrow_path: slot, ..
                }) = self.selected_mut()
                {
                    *slot = arrow_path;
                }
            }
        } else {
            self.defaults.arrow_path = arrow_path;
            if let Some(Shape::Arrow {
                arrow_path: slot, ..
            }) = self.draft.as_mut()
            {
                *slot = arrow_path;
            }
        }
    }

    /// Double-clicking a bend waypoint handle removes that bend.
    pub fn remove_bend_at(&mut self, x: f32, y: f32) -> bool {
        let Some(ix) = self.selected else {
            return false;
        };
        let Some(Handle::Bend(bend_ix)) = self.shapes.get(ix).and_then(|s| s.handle_at(x, y)) else {
            return false;
        };
        self.snapshot();
        if let Some(Shape::Arrow { bends, .. }) = Arc::make_mut(&mut self.shapes).get_mut(ix)
            && bend_ix < bends.len()
        {
            bends.remove(bend_ix);
            log::debug!("annotate: removed arrow bend {bend_ix} on shape {ix}");
            return true;
        }
        self.discard_snapshot();
        false
    }

    /// One undo step per style gesture. A palette click and every tick of a
    /// slider drag arrive as separate changes; without this, undoing a restyle
    /// would walk back through the drag a pixel at a time, and the history
    /// would be full of steps that only differ in colour.
    fn push_style_undo(&mut self) {
        let Some(ix) = self.selected else {
            return;
        };
        if self.style_run == Some(ix) {
            return;
        }
        self.push_history();
        self.style_run = Some(ix);
    }

    pub fn size_range(&self) -> (u32, u32) {
        self.active_tool().size_range()
    }

    fn selected_mut(&mut self) -> Option<&mut Shape> {
        let ix = self.selected?;
        Arc::make_mut(&mut self.shapes).get_mut(ix)
    }

    /// Whether an annotation sits under the point, without changing the pick.
    pub fn hits_at(&self, x: f32, y: f32) -> bool {
        self.shapes.iter().rev().any(|shape| shape.hits(x, y))
    }

    /// Pick the topmost annotation under the cursor. Returns whether one was hit.
    pub fn select_at(&mut self, x: f32, y: f32) -> bool {
        let picked = self
            .shapes
            .iter()
            .enumerate()
            .rev()
            .find(|(_, shape)| shape.hits(x, y))
            .map(|(ix, _)| ix);
        if picked != self.selected {
            // A style run's snapshot belongs to the shape it started on.
            self.style_run = None;
        }
        self.selected = picked;
        self.selected.is_some()
    }

    pub fn delete_selected(&mut self) -> bool {
        let Some(ix) = self.selected.take() else {
            return false;
        };
        if ix < self.shapes.len() {
            self.snapshot();
            Arc::make_mut(&mut self.shapes).remove(ix);
            self.editing = None;
            // A press that deleted mid-drag must not keep dragging the slot
            // this shape used to occupy, which now holds its neighbour.
            self.shift = None;
            return true;
        }
        false
    }

    /// Remember the current shapes so the next mutation can be undone.
    fn snapshot(&mut self) {
        self.push_history();
        // Anything else ends a style run: the next style edit is a new step.
        self.style_run = None;
    }

    fn push_history(&mut self) {
        if self.history.len() >= HISTORY_LIMIT {
            self.history.remove(0);
        }
        self.history.push(Arc::clone(&self.shapes));
    }

    fn discard_snapshot(&mut self) {
        self.history.pop();
    }

    pub fn is_editing(&self) -> bool {
        self.shift.is_some()
    }

    /// Handles drawn on the picked shape (live preview only).
    pub fn selected_handles(&self) -> Handles {
        self.selected
            .and_then(|ix| self.shapes.get(ix))
            .map(Shape::handles)
            .unwrap_or_else(Handles::new)
    }

    /// Start moving the picked shape, or the shape under the pointer. Handles
    /// take priority so a corner can be grabbed without reselecting.
    pub fn begin_edit(&mut self, x: f32, y: f32) -> EditStart {
        // A lost mouse-up would otherwise leave a stale drag behind.
        self.end_edit();
        self.commit();
        // A handle of the picked shape wins: its corner sticks out past the
        // shape and is often the only thing under the pointer.
        if let Some(ix) = self.selected
            && let Some(handle) = self.shapes.get(ix).and_then(|shape| shape.handle_at(x, y))
        {
            let original = self.shapes[ix].clone();
            self.snapshot();
            self.shift = Some(ShapeShift {
                index: ix,
                handle: Some(handle),
                origin: [x, y],
                original,
                applied: [0.0, 0.0],
                moved: false,
            });
            return EditStart::Handle;
        }
        // Otherwise take the topmost shape under the pointer, which is the one
        // the user sees. Preferring the picked shape here meant an overlap
        // dragged whichever was selected, even when another sat on top of it.
        if !self.select_at(x, y) {
            return EditStart::None;
        }
        let ix = self.selected.expect("select_at just set the pick");
        let original = self.shapes[ix].clone();
        self.snapshot();
        self.shift = Some(ShapeShift {
            index: ix,
            handle: None,
            origin: [x, y],
            original,
            applied: [0.0, 0.0],
            moved: false,
        });
        EditStart::Shape
    }

    /// Follow the pointer. `viewport` is the captured region in the same
    /// local coordinates, so a shape can never be dragged out of the image.
    /// Returns whether the shape actually moved: a pointer clamped against the
    /// edge must not repaint the canvas for nothing.
    pub fn drag_edit(&mut self, x: f32, y: f32, viewport: [f32; 2]) -> bool {
        let Some(shift) = self.shift.as_mut() else {
            return false;
        };
        let index = shift.index;
        if index >= self.shapes.len() {
            return false;
        }
        match shift.handle {
            Some(handle) => {
                let x = x.clamp(0.0, viewport[0]);
                let y = y.clamp(0.0, viewport[1]);
                let mut shape = shift.original.clone();
                shape.drag_handle(handle, x, y);
                Arc::make_mut(&mut self.shapes)[index] = shape;
                shift.moved = true;
                true
            }
            None => {
                let (ex, ey, ew, eh) = shift.original.extents();
                let dx = clamp_shift(x - shift.origin[0], ex, viewport[0] - ew);
                let dy = clamp_shift(y - shift.origin[1], ey, viewport[1] - eh);
                // The clamp pins the shape at the edge: past that point every
                // pointer move yields the offset already applied.
                if dx == shift.applied[0] && dy == shift.applied[1] {
                    return false;
                }
                shift.applied = [dx, dy];
                rebuild_shifted(
                    &mut Arc::make_mut(&mut self.shapes)[index],
                    &shift.original,
                    dx,
                    dy,
                );
                shift.moved = true;
                true
            }
        }
    }

    pub fn end_edit(&mut self) -> bool {
        let Some(shift) = self.shift.take() else {
            return false;
        };
        if !shift.moved {
            // A plain click on the picked shape must not add a history entry.
            self.discard_snapshot();
        }
        shift.moved
    }

    /// Double-clicking a text annotation reopens it in place. The original
    /// stays in `shapes` (hidden while typing) so cancelling restores it.
    pub fn begin_text_edit(&mut self, x: f32, y: f32) -> bool {
        if self.typing {
            // The first click of a double click may already have opened an
            // empty draft on top of the text the user wants to edit.
            let empty = matches!(
                self.draft,
                Some(Shape::Text { ref text, .. }) if text.is_empty()
            );
            if !empty {
                return false;
            }
            self.cancel_draft();
        }
        self.end_edit();
        self.commit();
        let Some(ix) = self
            .shapes
            .iter()
            .enumerate()
            .rev()
            .find(|(_, shape)| shape.hits(x, y))
            .map(|(ix, _)| ix)
        else {
            return false;
        };
        if !matches!(self.shapes[ix], Shape::Text { .. }) {
            return false;
        }
        self.snapshot();
        self.draft = Some(self.shapes[ix].clone());
        self.editing = Some(ix);
        self.selected = None;
        self.shift = None;
        self.typing = true;
        self.marked = None;
        true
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
                )
            )
    }

    pub fn can_undo(&self) -> bool {
        self.draft.is_some() || !self.shapes.is_empty() || !self.history.is_empty()
    }

    pub fn committed(&self) -> &[Shape] {
        &self.shapes
    }

    /// Handles a click while in multi-bend arrow mode (click start -> click
    /// bend(s) -> double-click finish). Returns true when consumed.
    pub fn click_multi_arrow(&mut self, x: f32, y: f32, double_click: bool) -> bool {
        if !self.multi_arrow {
            return false;
        }
        let p = [x, y];
        if double_click {
            if let Some(Shape::Arrow { from, to, bends, .. }) = self.draft.as_mut() {
                // The first click of a double-click already placed a bend at `p`.
                if bends.last().is_some_and(|last| length(*last, p) <= 8.0) {
                    bends.pop();
                }
                let last_anchor = bends.last().copied().unwrap_or(*from);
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
        if let Some(Shape::Arrow { from, to, bends, .. }) = self.draft.as_mut() {
            let last_anchor = bends.last().copied().unwrap_or(*from);
            if length(last_anchor, p) >= MIN_SPAN && bends.len() < MAX_HANDLES.saturating_sub(2) {
                bends.push(p);
            }
            *to = p;
        }
        true
    }

    /// Updates the rubber-band tip while placing a multi-bend arrow.
    pub fn pointer_hover(&mut self, x: f32, y: f32) -> bool {
        if !self.multi_arrow {
            return false;
        }
        if let Some(Shape::Arrow { to, .. }) = self.draft.as_mut() {
            *to = [x, y];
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
                self.draft = Some(Shape::Line {
                    from: p,
                    to: p,
                    style,
                })
            }
            Tool::Pen => {
                self.draft = Some(Shape::Pen {
                    points: vec![p],
                    style,
                })
            }
            Tool::Mosaic => {
                self.draft = Some(Shape::Mosaic {
                    from: p,
                    to: p,
                    style,
                })
            }
            Tool::Text => {
                self.draft = Some(Shape::Text {
                    at: p,
                    text: String::new(),
                    style,
                });
                self.typing = true;
                self.marked = None;
            }
            Tool::Step => {
                let number = self.next_step();
                self.snapshot();
                Arc::make_mut(&mut self.shapes).push(Shape::Step {
                    at: p,
                    number,
                    style,
                });
                // A stamp is finished the moment it lands: pick it like the
                // drag-drawn shapes so it can be restyled or deleted at once.
                self.selected = Some(self.shapes.len() - 1);
            }
        }
    }

    pub fn pointer_move(&mut self, x: f32, y: f32) {
        if let Some(origin) = self.arrow_press
            && length(origin, [x, y]) >= ARROW_DRAG_THRESHOLD
        {
            self.arrow_dragged = true;
        }
        match self.draft.as_mut() {
            Some(
                Shape::Rect { to, .. }
                | Shape::Arrow { to, .. }
                | Shape::Line { to, .. }
                | Shape::Mosaic { to, .. },
            ) => {
                *to = [x, y];
            }
            Some(Shape::Pen { points, .. }) => {
                let p = [x, y];
                if points.last().is_none_or(|last| length(*last, p) >= 1.0) {
                    points.push(p);
                }
            }
            _ => {}
        }
    }

    pub fn pointer_up(&mut self) {
        if self.multi_arrow {
            return;
        }
        if self.arrow_press.take().is_some()
            && matches!(self.draft, Some(Shape::Arrow { .. }))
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

    #[cfg(test)]
    pub fn insert_text(&mut self, text: &str) {
        if !self.typing {
            return;
        }
        if let Some(Shape::Text { text: buffer, .. }) = self.draft.as_mut() {
            buffer.push_str(text);
            self.marked = None;
        }
    }

    pub fn backspace(&mut self) {
        if self.multi_arrow {
            let empty = match self.draft.as_mut() {
                Some(Shape::Arrow { bends, .. }) => bends.pop().is_none(),
                _ => true,
            };
            if empty {
                self.cancel_draft();
            }
            return;
        }
        if !self.typing {
            return;
        }
        if let Some(Shape::Text { text, .. }) = self.draft.as_mut() {
            text.pop();
            self.marked = None;
        }
    }

    /// 正在输入的文本草稿。
    pub fn draft_text(&self) -> Option<&str> {
        if !self.typing {
            return None;
        }
        match self.draft.as_ref()? {
            Shape::Text { text, .. } => Some(text),
            _ => None,
        }
    }

    /// Style snapshot of the in-progress draft, for the IME caret.
    pub fn draft_style(&self) -> Option<Style> {
        self.draft.as_ref().map(Shape::style)
    }

    /// 正在输入的文本草稿的插入点，选区局部坐标。
    pub fn draft_origin(&self) -> Option<[f32; 2]> {
        if !self.typing {
            return None;
        }
        match self.draft.as_ref()? {
            Shape::Text { at, .. } => Some(*at),
            _ => None,
        }
    }

    pub fn text_length_utf16(&self) -> Option<usize> {
        Some(self.draft_text()?.encode_utf16().count())
    }

    /// 取 UTF-16 范围的文本，并返回按字符边界调整后的范围。
    pub fn text_for_range(&self, range: Range<usize>) -> Option<(String, Range<usize>)> {
        let text = self.draft_text()?;
        let range = utf16_range_to_byte(text, range);
        Some((
            text[range.clone()].to_string(),
            byte_to_utf16(text, range.start)..byte_to_utf16(text, range.end),
        ))
    }

    pub fn marked_text_range(&self) -> Option<Range<usize>> {
        let text = self.draft_text()?;
        let marked = self.marked.as_ref()?;
        Some(byte_to_utf16(text, marked.start)..byte_to_utf16(text, marked.end))
    }

    pub(crate) fn marked_byte_range(&self) -> Option<Range<usize>> {
        let text = self.draft_text()?;
        let marked = self.marked.as_ref()?;
        let start = marked.start.min(text.len());
        let end = marked.end.min(text.len());
        (start < end && text.is_char_boundary(start) && text.is_char_boundary(end))
            .then_some(start..end)
    }

    /// 输入法提交或直接输入：替换 `range`（缺省为预编辑区，再缺省为末尾）。
    pub fn replace_text(&mut self, range: Option<Range<usize>>, new_text: &str) {
        self.splice_text(range, new_text, false);
    }

    /// 输入法组合中：替换预编辑区并标记新文本。
    pub fn replace_and_mark_text(&mut self, range: Option<Range<usize>>, new_text: &str) {
        self.splice_text(range, new_text, true);
    }

    pub fn unmark_text(&mut self) {
        self.marked = None;
    }

    fn splice_text(&mut self, range: Option<Range<usize>>, new_text: &str, mark: bool) {
        if !self.typing {
            return;
        }
        let marked = self.marked.clone();
        let Some(Shape::Text { text, .. }) = self.draft.as_mut() else {
            return;
        };
        let range = range
            .map(|range| utf16_range_to_byte(text, range))
            .or_else(|| marked.map(|range| range.start.min(text.len())..range.end.min(text.len())))
            .unwrap_or(text.len()..text.len());
        text.replace_range(range.clone(), new_text);
        self.marked =
            (mark && !new_text.is_empty()).then(|| range.start..range.start + new_text.len());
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
        if let Some(previous) = self.history.pop() {
            self.shapes = previous;
        } else {
            Arc::make_mut(&mut self.shapes).pop();
        }
        self.editing = None;
        // The run's snapshot was just consumed, so the next style edit needs
        // a fresh one or it could never be undone.
        self.style_run = None;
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
        self.style_run = None;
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

    pub(super) fn visible(&self) -> impl Iterator<Item = &Shape> {
        self.shapes
            .iter()
            .enumerate()
            .filter(|(ix, _)| Some(*ix) != self.editing)
            .map(|(_, shape)| shape)
            .chain(self.draft.as_ref())
    }

    pub(crate) fn needs_source(&self) -> bool {
        self.visible()
            .any(|shape| matches!(shape, Shape::Mosaic { .. }))
    }
}

fn utf16_to_byte(text: &str, offset: usize) -> usize {
    let mut used = 0;
    for (ix, ch) in text.char_indices() {
        if used >= offset {
            return ix;
        }
        used += ch.len_utf16();
    }
    text.len()
}

fn byte_to_utf16(text: &str, offset: usize) -> usize {
    text[..offset.min(text.len())].encode_utf16().count()
}

pub(super) fn utf16_range_to_byte(text: &str, range: Range<usize>) -> Range<usize> {
    let start = utf16_to_byte(text, range.start);
    start..utf16_to_byte(text, range.end).max(start)
}


pub(super) fn aabb(from: [f32; 2], to: [f32; 2]) -> (f32, f32, f32, f32) {
    let x = from[0].min(to[0]);
    let y = from[1].min(to[1]);
    (x, y, (from[0] - to[0]).abs(), (from[1] - to[1]).abs())
}

pub(super) fn scaled_aabb(from: [f32; 2], to: [f32; 2], scale: f32) -> (i32, i32, u32, u32) {
    let (x, y, w, h) = aabb(from, to);
    (
        (x * scale).round() as i32,
        (y * scale).round() as i32,
        (w * scale).round().max(1.0) as u32,
        (h * scale).round().max(1.0) as u32,
    )
}

fn span(from: [f32; 2], to: [f32; 2]) -> (f32, f32) {
    ((from[0] - to[0]).abs(), (from[1] - to[1]).abs())
}

/// Clamp a drag delta so a shape of size `extent` keeps its whole body inside
/// `[0, limit]`. A shape wider than the region is pinned to the near edge
/// instead of collapsing the clamp range.
fn clamp_shift(delta: f32, start: f32, max_start: f32) -> f32 {
    let low = -start;
    let high = max_start - start;
    if high >= low {
        delta.clamp(low, high)
    } else {
        low
    }
}

/// Rewrite `slot` as `original` moved by `(dx, dy)`. The result comes from the
/// original every time, so a drag cannot drift, but a freehand stroke rebuilds
/// its point list in the slot's own buffer: copying the whole stroke on every
/// pointer move was the last allocation left in the drag path.
fn rebuild_shifted(slot: &mut Shape, original: &Shape, dx: f32, dy: f32) {
    if let (
        Shape::Pen {
            points: dst,
            style: dst_style,
        },
        Shape::Pen {
            points: src,
            style: src_style,
        },
    ) = (&mut *slot, original)
    {
        *dst_style = *src_style;
        dst.clear();
        dst.extend(src.iter().map(|p| [p[0] + dx, p[1] + dy]));
        return;
    }
    *slot = original.clone();
    slot.shift(dx, dy);
}

fn length(from: [f32; 2], to: [f32; 2]) -> f32 {
    let dx = from[0] - to[0];
    let dy = from[1] - to[1];
    dx.hypot(dy)
}

fn point_to_segment(x: f32, y: f32, from: [f32; 2], to: [f32; 2]) -> f32 {
    let dx = to[0] - from[0];
    let dy = to[1] - from[1];
    let squared = dx * dx + dy * dy;
    if squared < f32::EPSILON {
        return length(from, [x, y]);
    }
    let t = (((x - from[0]) * dx + (y - from[1]) * dy) / squared).clamp(0.0, 1.0);
    length([from[0] + t * dx, from[1] + t * dy], [x, y])
}

/// Winding-order agnostic: the point is inside when all three edge cross
/// products share a sign (zero counts as inside, so the edges are pickable).
fn point_in_triangle(p: [f32; 2], a: [f32; 2], b: [f32; 2], c: [f32; 2]) -> bool {
    let cross = |u: [f32; 2], v: [f32; 2], w: [f32; 2]| {
        (v[0] - u[0]) * (w[1] - u[1]) - (v[1] - u[1]) * (w[0] - u[0])
    };
    let sides = [cross(a, b, p), cross(b, c, p), cross(c, a, p)];
    sides.iter().all(|d| *d >= 0.0) || sides.iter().all(|d| *d <= 0.0)
}

