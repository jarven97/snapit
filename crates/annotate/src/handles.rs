//! Grab handles for resizing and bending selected annotations.

use super::geom::{aabb, constrain_angle_45, constrain_square, length, point_to_segment};
use super::shape::Shape;
use super::{BEND_SNAP_STRAIGHT, HANDLE_HIT, MIN_SPAN};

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

    pub(super) fn push(&mut self, handle: Handle, at: [f32; 2]) {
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

fn push_box_handles(handles: &mut Handles, from: [f32; 2], to: [f32; 2]) {
    let (x, y, w, h) = aabb(from, to);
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

pub(super) fn drag_box_handle(
    from: &mut [f32; 2],
    to: &mut [f32; 2],
    handle: Handle,
    x: f32,
    y: f32,
    constrain: bool,
) {
    let (bx, by, w, h) = aabb(*from, *to);
    let (mut left, mut top, mut right, mut bottom) = (bx, by, bx + w, by + h);
    let min = MIN_SPAN;
    let (x, y) = if constrain {
        match handle {
            Handle::NorthWest => {
                let p = constrain_square([right, bottom], [x.min(right - min), y.min(bottom - min)]);
                (p[0], p[1])
            }
            Handle::NorthEast => {
                let p = constrain_square([left, bottom], [x.max(left + min), y.min(bottom - min)]);
                (p[0], p[1])
            }
            Handle::SouthEast => {
                let p = constrain_square([left, top], [x.max(left + min), y.max(top + min)]);
                (p[0], p[1])
            }
            Handle::SouthWest => {
                let p = constrain_square([right, top], [x.min(right - min), y.max(top + min)]);
                (p[0], p[1])
            }
            _ => (x, y),
        }
    } else {
        (x, y)
    };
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

impl Shape {
    /// Grab points this shape exposes; empty for pen strokes and the tools
    /// whose geometry is a single anchor (text, step).
    pub fn handles(&self) -> Handles {
        let mut handles = Handles::new();
        match self {
            Self::Rect { from, to, .. } | Self::Spotlight { from, to, .. } => {
                push_box_handles(&mut handles, *from, *to)
            }
            Self::Mosaic {
                from,
                to,
                mosaic_style,
                ..
            } if !mosaic_style.is_brush() => push_box_handles(&mut handles, *from, *to),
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
            Self::Step { tail: Some(tip), .. } => {
                handles.push(Handle::End, *tip);
            }
            Self::Loupe { source, lens, .. } => {
                handles.push(Handle::Start, *source);
                handles.push(Handle::End, *lens);
            }
            _ => {}
        }
        handles
    }

    pub(super) fn handle_at(&self, x: f32, y: f32) -> Option<Handle> {
        self.handles()
            .iter()
            .find(|(_, at)| length(*at, [x, y]) <= HANDLE_HIT)
            .map(|(handle, _)| *handle)
    }

    /// Move one handle to `(x, y)`. Box handles keep the opposite side fixed
    /// and stop at `MIN_SPAN`, so a rectangle never collapses into a line.
    pub(super) fn drag_handle(&mut self, handle: Handle, x: f32, y: f32, constrain: bool) {
        match self {
            Self::Rect { from, to, .. } | Self::Mosaic { from, to, .. } => {
                drag_box_handle(from, to, handle, x, y, constrain);
            }
            Self::Spotlight {
                from,
                to,
                spotlight_style,
                ..
            } => {
                drag_box_handle(
                    from,
                    to,
                    handle,
                    x,
                    y,
                    constrain || *spotlight_style == snapit_store::SpotlightStyle::Circle,
                );
            }
            Self::Arrow {
                from, to, bends, ..
            }
            | Self::Line {
                from, to, bends, ..
            } => match handle {
                Handle::Start => {
                    *from = if constrain {
                        let anchor = bends.first().copied().unwrap_or(*to);
                        constrain_angle_45(anchor, [x, y])
                    } else {
                        [x, y]
                    };
                }
                Handle::End => {
                    *to = if constrain {
                        let anchor = bends.last().copied().unwrap_or(*from);
                        constrain_angle_45(anchor, [x, y])
                    } else {
                        [x, y]
                    };
                }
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
            Self::Step { tail: Some(tip), .. } if handle == Handle::End => {
                *tip = [x, y];
            }
            Self::Loupe { source, lens, .. } => match handle {
                Handle::Start => *source = [x, y],
                Handle::End => *lens = [x, y],
                _ => {}
            },
            _ => {}
        }
    }
}
