//! Pure 2D geometry helpers shared across annotation shape hit-testing, constraints, and baking.

use super::shape::Shape;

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

pub(super) fn span(from: [f32; 2], to: [f32; 2]) -> (f32, f32) {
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
            pen_style: dst_pen_style,
            style: dst_style,
        },
        Shape::Pen {
            points: src,
            pen_style: src_pen_style,
            style: src_style,
        },
    ) = (&mut *slot, original)
    {
        *dst_pen_style = *src_pen_style;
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

/// Snaps `target` so the rectangle from `origin` to `target` is a square.
pub(super) fn constrain_square(origin: [f32; 2], target: [f32; 2]) -> [f32; 2] {
    let dx = target[0] - origin[0];
    let dy = target[1] - origin[1];
    let side = dx.abs().max(dy.abs());
    [
        origin[0] + side * if dx < 0.0 { -1.0 } else { 1.0 },
        origin[1] + side * if dy < 0.0 { -1.0 } else { 1.0 },
    ]
}

/// Snaps `target` relative to `origin` onto the nearest 45-degree ray.
pub(super) fn constrain_angle_45(origin: [f32; 2], target: [f32; 2]) -> [f32; 2] {
    let dx = target[0] - origin[0];
    let dy = target[1] - origin[1];
    let r = dx.hypot(dy);
    if r < f32::EPSILON {
        return target;
    }
    let step = std::f32::consts::FRAC_PI_4;
    let snapped = (dy.atan2(dx) / step).round() * step;
    [origin[0] + r * snapped.cos(), origin[1] + r * snapped.sin()]
}

pub(super) fn point_to_segment(x: f32, y: f32, from: [f32; 2], to: [f32; 2]) -> f32 {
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
pub(super) fn point_in_triangle(p: [f32; 2], a: [f32; 2], b: [f32; 2], c: [f32; 2]) -> bool {
    let cross = |u: [f32; 2], v: [f32; 2], w: [f32; 2]| {
        (v[0] - u[0]) * (w[1] - u[1]) - (v[1] - u[1]) * (w[0] - u[0])
    };
    let sides = [cross(a, b, p), cross(b, c, p), cross(c, a, p)];
    sides.iter().all(|d| *d >= 0.0) || sides.iter().all(|d| *d <= 0.0)
}
