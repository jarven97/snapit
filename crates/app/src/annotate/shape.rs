//! Annotation tools, styles, handles, shape geometry, and hit-testing.

use snapit_store::{
    AnnotationStyle, AnnotationTool, ArrowPath, ArrowStyle, LineStyle, MosaicStyle, PenStyle,
    RectStyle, SpotlightStyle, StepStyle, TextFont, TextStyle,
};

use super::arrow::*;
pub(super) use super::geom::{
    aabb, clamp_shift, length, point_in_triangle, point_to_segment, rebuild_shifted, span,
};
pub use super::handles::{EditStart, Handle, Handles};
use super::line::{line_bounds_extra, line_hits};
use super::mosaic_blur::mosaic_brush_radius;
use super::rect::rect_hits;
use super::text::text_extents;
use super::{HIT_SLACK, MIN_SPAN};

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
    Spotlight,
    Loupe,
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
            Self::Spotlight => AnnotationTool::Spotlight,
            Self::Loupe => AnnotationTool::Loupe,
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
            AnnotationTool::Spotlight => Self::Spotlight,
            AnnotationTool::Loupe => Self::Loupe,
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
            Self::Spotlight => 7,
            Self::Loupe => 8,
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



#[derive(Clone, Debug)]
pub enum Shape {
    Rect {
        from: [f32; 2],
        to: [f32; 2],
        rect_style: RectStyle,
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
        line_style: LineStyle,
        arrow_path: ArrowPath,
        style: Style,
    },
    Pen {
        points: Vec<[f32; 2]>,
        pen_style: PenStyle,
        style: Style,
    },
    Mosaic {
        from: [f32; 2],
        to: [f32; 2],
        points: Vec<[f32; 2]>,
        mosaic_style: MosaicStyle,
        style: Style,
    },
    Text {
        at: [f32; 2],
        text: String,
        text_style: TextStyle,
        text_font: TextFont,
        style: Style,
    },
    Step {
        at: [f32; 2],
        number: u32,
        step_style: StepStyle,
        tail: Option<[f32; 2]>,
        style: Style,
    },
    Spotlight {
        from: [f32; 2],
        to: [f32; 2],
        spotlight_style: SpotlightStyle,
        style: Style,
    },
    Loupe {
        source: [f32; 2],
        lens: [f32; 2],
        style: Style,
    },
}

impl Shape {
    pub(super) fn is_meaningful(&self) -> bool {
        match self {
            Self::Rect { from, to, .. } | Self::Spotlight { from, to, .. } => {
                let (w, h) = span(*from, *to);
                w >= MIN_SPAN && h >= MIN_SPAN
            }
            Self::Mosaic {
                from,
                to,
                points,
                mosaic_style,
                ..
            } => {
                if mosaic_style.is_brush() {
                    !points.is_empty()
                } else {
                    let (w, h) = span(*from, *to);
                    w >= MIN_SPAN && h >= MIN_SPAN
                }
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
            Self::Step { .. } | Self::Loupe { .. } => true,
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
            Self::Spotlight { .. } => Tool::Spotlight,
            Self::Loupe { .. } => Tool::Loupe,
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
            | Self::Step { style, .. }
            | Self::Spotlight { style, .. }
            | Self::Loupe { style, .. } => *style,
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
            | Self::Step { style, .. }
            | Self::Spotlight { style, .. }
            | Self::Loupe { style, .. } => style,
        }
    }

    /// Painted extents without the selection padding; used to keep a dragged
    /// shape inside the captured region.
    pub(crate) fn extents(&self) -> (f32, f32, f32, f32) {
        match self {
            Self::Rect { from, to, .. } | Self::Spotlight { from, to, .. } => aabb(*from, *to),
            Self::Mosaic {
                from,
                to,
                points,
                mosaic_style,
                style,
            } => {
                if mosaic_style.is_brush() {
                    let (x, y, w, h) = points_aabb(points);
                    let r = mosaic_brush_radius(style.size);
                    (x - r, y - r, w + r * 2.0, h + r * 2.0)
                } else {
                    aabb(*from, *to)
                }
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
                    aabb(*from, *to)
                } else {
                    let spine = arrow_spine_points(*from, bends, *to, *arrow_path);
                    points_aabb(&spine)
                }
            }
            Self::Pen { points, .. } => points_aabb(points),
            Self::Text {
                at,
                text,
                text_style,
                style,
                ..
            } => {
                let (w, h) = text_extents(text, *text_style, style.size);
                (at[0], at[1], w, h)
            }
            Self::Step { at, tail, style, .. } => {
                let mut min_x = at[0] - style.size;
                let mut min_y = at[1] - style.size;
                let mut max_x = at[0] + style.size;
                let mut max_y = at[1] + style.size;
                if let Some(tip) = tail {
                    min_x = min_x.min(tip[0]);
                    min_y = min_y.min(tip[1]);
                    max_x = max_x.max(tip[0]);
                    max_y = max_y.max(tip[1]);
                }
                (min_x, min_y, max_x - min_x, max_y - min_y)
            }
            Self::Loupe { source, lens, style } => {
                let r = style.size;
                let sr = r / super::loupe::LOUPE_ZOOM;
                let min_x = (lens[0] - r).min(source[0] - sr);
                let min_y = (lens[1] - r).min(source[1] - sr);
                let max_x = (lens[0] + r).max(source[0] + sr);
                let max_y = (lens[1] + r).max(source[1] + sr);
                (min_x, min_y, max_x - min_x, max_y - min_y)
            }
        }
    }

    pub(crate) fn shift(&mut self, dx: f32, dy: f32) {
        match self {
            Self::Rect { from, to, .. } | Self::Spotlight { from, to, .. } => {
                from[0] += dx;
                from[1] += dy;
                to[0] += dx;
                to[1] += dy;
            }
            Self::Mosaic {
                from, to, points, ..
            } => {
                from[0] += dx;
                from[1] += dy;
                to[0] += dx;
                to[1] += dy;
                for p in points {
                    p[0] += dx;
                    p[1] += dy;
                }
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
            Self::Text { at, .. } => {
                at[0] += dx;
                at[1] += dy;
            }
            Self::Step { at, tail, .. } => {
                at[0] += dx;
                at[1] += dy;
                if let Some(tip) = tail {
                    tip[0] += dx;
                    tip[1] += dy;
                }
            }
            Self::Loupe { source, lens, .. } => {
                source[0] += dx;
                source[1] += dy;
                lens[0] += dx;
                lens[1] += dy;
            }
        }
    }

    pub(crate) fn intersects(&self, clip: [f32; 4]) -> bool {
        let (x, y, w, h) = self.bounds();
        let pad = self.style().size.max(4.0);
        x - pad < clip[2] && x + w + pad > clip[0] && y - pad < clip[3] && y + h + pad > clip[1]
    }

    /// Whether a picked shape gets the blue bounding box. Tools whose own
    /// silhouette already reads as "selected" skip it: strokes and lines have
    /// grab handles on their corners/endpoints, a filled mosaic block is its
    /// own rectangle, and a numbered badge sits under the style panel. Pen
    /// strokes and text are irregular, so they keep the frame.
    pub(super) fn shows_bounds_outline(&self) -> bool {
        matches!(self, Self::Pen { .. } | Self::Text { .. })
    }

    /// Selection-local bounding box, padded so the highlight is visible.
    pub(super) fn bounds(&self) -> (f32, f32, f32, f32) {
        match self {
            Self::Rect {
                from, to, style, ..
            } => {
                let (x, y, w, h) = aabb(*from, *to);
                let pad = style.size.max(4.0) / 2.0 + 4.0;
                (x - pad, y - pad, w + pad * 2.0, h + pad * 2.0)
            }
            Self::Spotlight { from, to, .. } => {
                let (x, y, w, h) = aabb(*from, *to);
                (x - 6.0, y - 6.0, w + 12.0, h + 12.0)
            }
            Self::Mosaic {
                from,
                to,
                points,
                mosaic_style,
                style,
            } => {
                if mosaic_style.is_brush() {
                    let (x, y, w, h) = points_aabb(points);
                    let pad = mosaic_brush_radius(style.size) + 4.0;
                    (x - pad, y - pad, w + pad * 2.0, h + pad * 2.0)
                } else {
                    let (x, y, w, h) = aabb(*from, *to);
                    let pad = style.size.max(4.0) / 2.0 + 4.0;
                    (x - pad, y - pad, w + pad * 2.0, h + pad * 2.0)
                }
            }
            Self::Line {
                from,
                to,
                bends,
                line_style,
                arrow_path,
                style,
            } => {
                let (x, y, w, h) = if bends.is_empty() {
                    aabb(*from, *to)
                } else {
                    points_aabb(&arrow_spine_points(*from, bends, *to, *arrow_path))
                };
                let pad = style.size.max(4.0) / 2.0 + line_bounds_extra(*line_style, style.size) + 4.0;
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
            Self::Pen {
                points,
                pen_style,
                style,
            } => {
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
                let pad = pen_stroke_width(*pen_style, style.size) / 2.0 + 4.0;
                (x0 - pad, y0 - pad, x1 - x0 + pad * 2.0, y1 - y0 + pad * 2.0)
            }
            Self::Text {
                at,
                text,
                text_style,
                style,
                ..
            } => {
                let (w, h) = text_extents(text, *text_style, style.size);
                (at[0] - 4.0, at[1] - 4.0, w + 8.0, h + 8.0)
            }
            Self::Step { at, tail, style, .. } => {
                let r = style.size;
                let mut min_x = at[0] - r;
                let mut min_y = at[1] - r;
                let mut max_x = at[0] + r;
                let mut max_y = at[1] + r;
                if let Some(tip) = tail {
                    min_x = min_x.min(tip[0]);
                    min_y = min_y.min(tip[1]);
                    max_x = max_x.max(tip[0]);
                    max_y = max_y.max(tip[1]);
                }
                (min_x - 4.0, min_y - 4.0, max_x - min_x + 8.0, max_y - min_y + 8.0)
            }
            Self::Loupe { .. } => {
                let (x, y, w, h) = self.extents();
                (x - 6.0, y - 6.0, w + 12.0, h + 12.0)
            }
        }
    }

    pub(super) fn hits(&self, x: f32, y: f32) -> bool {
        match self {
            Self::Rect {
                from,
                to,
                rect_style,
                style,
            } => rect_hits(*from, *to, *rect_style, style.size, x, y),
            Self::Mosaic {
                from,
                to,
                points,
                mosaic_style,
                style,
            } => {
                if mosaic_style.is_brush() {
                    let slack = mosaic_brush_radius(style.size) + HIT_SLACK;
                    points
                        .windows(2)
                        .any(|pair| point_to_segment(x, y, pair[0], pair[1]) <= slack)
                        || points.first().is_some_and(|p| length(*p, [x, y]) <= slack)
                } else {
                    let (bx, by, w, h) = aabb(*from, *to);
                    let slack = (style.size / 2.0 + HIT_SLACK).max(8.0);
                    (bx - slack..=bx + w + slack).contains(&x)
                        && (by - slack..=by + h + slack).contains(&y)
                }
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
                line_style,
                arrow_path,
                style,
            } => line_hits(*from, *to, bends, *line_style, *arrow_path, style.size, x, y),
            Self::Pen {
                points,
                pen_style,
                style,
            } => {
                let slack = pen_stroke_width(*pen_style, style.size) / 2.0 + HIT_SLACK;
                points
                    .windows(2)
                    .any(|pair| point_to_segment(x, y, pair[0], pair[1]) <= slack)
                    || points.first().is_some_and(|p| length(*p, [x, y]) <= slack)
            }
            Self::Text { .. } | Self::Step { .. } | Self::Spotlight { .. } => {
                let (bx, by, w, h) = self.bounds();
                (bx..=bx + w).contains(&x) && (by..=by + h).contains(&y)
            }
            Self::Loupe { source, lens, style } => {
                length(*lens, [x, y]) <= style.size + HIT_SLACK
                    || length(*source, [x, y]) <= style.size / super::loupe::LOUPE_ZOOM + HIT_SLACK
                    || point_to_segment(x, y, *source, *lens) <= HIT_SLACK
            }
        }
    }
}

pub(super) fn pen_stroke_width(pen_style: PenStyle, size: f32) -> f32 {
    match pen_style {
        PenStyle::Normal => size,
        PenStyle::Highlighter | PenStyle::StraightHighlighter => (size * 3.0).max(12.0),
    }
}




