//! Annotation tools, styles, handles, shape geometry, and hit-testing.

use snapit_store::{AnnotationStyle, AnnotationTool, ArrowPath, ArrowStyle};

use super::arrow::*;
use super::{BEND_SNAP_STRAIGHT, HANDLE_HIT, HIT_SLACK, MIN_SPAN};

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
    pub(super) fn from_config(style: AnnotationStyle) -> Self {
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

pub(super) const MAX_HANDLES: usize = 16;

/// The grab points of one shape, in a fixed buffer. Hit-testing and painting
/// ask for these on every pointer move and every frame without heap allocation.
pub struct Handles {
    items: [(Handle, [f32; 2]); MAX_HANDLES],
    len: usize,
}

impl Handles {
    pub(super) const fn new() -> Self {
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
        bends: Vec<[f32; 2]>,
        arrow_path: ArrowPath,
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
    pub(super) fn is_meaningful(&self) -> bool {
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
            }
            | Self::Line {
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
            Self::Pen { points, .. } => !points.is_empty(),
            Self::Text { text, .. } => !text.is_empty(),
            Self::Step { .. } => true,
        }
    }

    pub(super) fn tool(&self) -> Tool {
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

    pub(super) fn style(&self) -> Style {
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

    pub(super) fn style_mut(&mut self) -> &mut Style {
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
            Self::Rect { from, to, .. } | Self::Mosaic { from, to, .. } => aabb(*from, *to),
            Self::Arrow {
                from,
                to,
                bends,
                arrow_path,
                ..
            }
            | Self::Line {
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
            Self::Rect { from, to, .. } | Self::Mosaic { from, to, .. } => {
                from[0] += dx;
                from[1] += dy;
                to[0] += dx;
                to[1] += dy;
            }
            Self::Arrow {
                from, to, bends, ..
            }
            | Self::Line {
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
            }
            | Self::Line {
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

    pub(super) fn handle_at(&self, x: f32, y: f32) -> Option<Handle> {
        self.handles()
            .iter()
            .find(|(_, at)| length(*at, [x, y]) <= HANDLE_HIT)
            .map(|(handle, _)| *handle)
    }

    /// Move one handle to `(x, y)`. Box handles keep the opposite side fixed
    /// and stop at `MIN_SPAN`, so a rectangle never collapses into a line.
    pub(super) fn drag_handle(&mut self, handle: Handle, x: f32, y: f32) {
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
            }
            | Self::Line {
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
            _ => {}
        }
    }

    /// Selection-local bounding box, padded so the highlight is visible.
    pub(super) fn bounds(&self) -> (f32, f32, f32, f32) {
        match self {
            Self::Rect {
                from, to, style, ..
            }
            | Self::Mosaic { from, to, style } => {
                let (x, y, w, h) = aabb(*from, *to);
                let pad = style.size.max(4.0) / 2.0 + 4.0;
                (x - pad, y - pad, w + pad * 2.0, h + pad * 2.0)
            }
            Self::Line {
                from,
                to,
                bends,
                arrow_path,
                style,
            } => {
                let (x, y, w, h) = if bends.is_empty() {
                    aabb(*from, *to)
                } else {
                    points_aabb(&arrow_spine_points(*from, bends, *to, *arrow_path))
                };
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

    pub(super) fn hits(&self, x: f32, y: f32) -> bool {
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
            Self::Line {
                from,
                to,
                bends,
                arrow_path,
                style,
            } => {
                let slack = style.size / 2.0 + HIT_SLACK;
                if bends.is_empty() {
                    point_to_segment(x, y, *from, *to) <= slack
                } else {
                    let spine = arrow_spine_points(*from, bends, *to, *arrow_path);
                    spine
                        .windows(2)
                        .any(|pair| point_to_segment(x, y, pair[0], pair[1]) <= slack)
                }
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
pub(super) fn clamp_shift(delta: f32, start: f32, max_start: f32) -> f32 {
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
pub(super) fn rebuild_shifted(slot: &mut Shape, original: &Shape, dx: f32, dy: f32) {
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

pub(super) fn length(from: [f32; 2], to: [f32; 2]) -> f32 {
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

