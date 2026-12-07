//! Arrow geometry, spline sampling, and shared render plans used by both the
//! live GPUI canvas and the tiny-skia SDR/HDR exporter.

use super::{ARROW_HEAD_BASE, ARROW_HEAD_PER_WIDTH, ArrowPath, ArrowStyle, MIN_SPAN, length};

/// Precomputed arrow drawing primitives shared by both the live GPUI canvas
/// renderer and the tiny-skia SDR/HDR exporter so both paths stay in exact
/// geometric parity.
pub(super) enum ArrowRenderPlan {
    Classic {
        shaft: Vec<[f32; 2]>,
        tip: [f32; 2],
        head: [[f32; 2]; 2],
    },
    Hollow {
        shaft: Vec<[f32; 2]>,
        tip: [f32; 2],
        head: [[f32; 2]; 2],
    },
    Tapered {
        polygon: Vec<[f32; 2]>,
    },
    Barbed {
        shaft: Vec<[f32; 2]>,
        tip: [f32; 2],
        head: [[f32; 2]; 2],
        notch: [f32; 2],
    },
    Open {
        spine: Vec<[f32; 2]>,
        tip: [f32; 2],
        head: [[f32; 2]; 2],
    },
    Dashed {
        segments: Vec<([f32; 2], [f32; 2])>,
        tip: [f32; 2],
        head: [[f32; 2]; 2],
    },
    Dot {
        shaft: Vec<[f32; 2]>,
        dot: [f32; 2],
        dot_radius: f32,
        tip: [f32; 2],
        head: [[f32; 2]; 2],
    },
    Double {
        shaft: Vec<[f32; 2]>,
        end_tip: [f32; 2],
        end_head: [[f32; 2]; 2],
        start_tip: [f32; 2],
        start_head: [[f32; 2]; 2],
    },
    HollowDouble {
        shaft: Vec<[f32; 2]>,
        end_tip: [f32; 2],
        end_head: [[f32; 2]; 2],
        start_tip: [f32; 2],
        start_head: [[f32; 2]; 2],
    },
}

pub(super) fn dot_anchor_radius(stroke_size: f32) -> f32 {
    (stroke_size * 1.15).max(3.0)
}

pub(super) fn build_arrow_render_plan(
    from: [f32; 2],
    bends: &[[f32; 2]],
    to: [f32; 2],
    arrow_style: ArrowStyle,
    arrow_path: ArrowPath,
    stroke_size: f32,
) -> Option<ArrowRenderPlan> {
    let spine = arrow_spine_points(from, bends, to, arrow_path);
    let total_len = polyline_length(&spine);
    if total_len < MIN_SPAN {
        return None;
    }
    match arrow_style {
        ArrowStyle::Classic => {
            let head_len = arrow_head(stroke_size).min(total_len * 0.8);
            let (tip, head) = spine_end_head(&spine, head_len)?;
            let shaft = trim_polyline(&spine, 0.0, head_len * 0.55);
            Some(ArrowRenderPlan::Classic { shaft, tip, head })
        }
        ArrowStyle::Hollow => {
            let head_len = arrow_head(stroke_size).min(total_len * 0.8);
            let (tip, head) = spine_end_head(&spine, head_len)?;
            let shaft = trim_polyline(&spine, 0.0, head_len * 0.98);
            Some(ArrowRenderPlan::Hollow { shaft, tip, head })
        }
        ArrowStyle::Tapered => {
            let polygon = tapered_spine_polygon(&spine, stroke_size)?;
            Some(ArrowRenderPlan::Tapered { polygon })
        }
        ArrowStyle::Barbed => {
            let head_len = (arrow_head(stroke_size) * 1.1).min(total_len * 0.8);
            let (tip, head) = spine_end_head(&spine, head_len)?;
            let notch = point_from_end(&spine, head_len * 0.68);
            let shaft = trim_polyline(&spine, 0.0, head_len * 0.66);
            Some(ArrowRenderPlan::Barbed {
                shaft,
                tip,
                head,
                notch,
            })
        }
        ArrowStyle::Open => {
            let head_len = arrow_head(stroke_size).min(total_len * 0.8);
            let (tip, head) = spine_end_head(&spine, head_len)?;
            Some(ArrowRenderPlan::Open { spine, tip, head })
        }
        ArrowStyle::Dashed => {
            let head_len = arrow_head(stroke_size).min(total_len * 0.8);
            let (tip, head) = spine_end_head(&spine, head_len)?;
            let shaft = trim_polyline(&spine, 0.0, head_len * 0.55);
            let dash = (stroke_size * 2.4).max(5.0);
            let gap = (stroke_size * 1.7).max(4.0);
            let segments = dashed_segments(&shaft, dash, gap);
            Some(ArrowRenderPlan::Dashed {
                segments,
                tip,
                head,
            })
        }
        ArrowStyle::Dot => {
            let head_len = arrow_head(stroke_size).min(total_len * 0.8);
            let (tip, head) = spine_end_head(&spine, head_len)?;
            let dot = spine[0];
            let dot_radius = dot_anchor_radius(stroke_size);
            let shaft = trim_polyline(&spine, 0.0, head_len * 0.55);
            Some(ArrowRenderPlan::Dot {
                shaft,
                dot,
                dot_radius,
                tip,
                head,
            })
        }
        ArrowStyle::Double => {
            let head_len = arrow_head(stroke_size).min(total_len * 0.45);
            let (end_tip, end_head) = spine_end_head(&spine, head_len)?;
            let (start_tip, start_head) = spine_start_head(&spine, head_len)?;
            let shaft = trim_polyline(&spine, head_len * 0.55, head_len * 0.55);
            Some(ArrowRenderPlan::Double {
                shaft,
                end_tip,
                end_head,
                start_tip,
                start_head,
            })
        }
        ArrowStyle::HollowDouble => {
            let head_len = arrow_head(stroke_size).min(total_len * 0.45);
            let (end_tip, end_head) = spine_end_head(&spine, head_len)?;
            let (start_tip, start_head) = spine_start_head(&spine, head_len)?;
            let shaft = trim_polyline(&spine, head_len * 0.98, head_len * 0.98);
            Some(ArrowRenderPlan::HollowDouble {
                shaft,
                end_tip,
                end_head,
                start_tip,
                start_head,
            })
        }
    }
}

pub(super) fn arrow_head(width: f32) -> f32 {
    ARROW_HEAD_BASE + width.max(0.0) * ARROW_HEAD_PER_WIDTH
}

pub(super) fn arrow_geometry(
    from: [f32; 2],
    to: [f32; 2],
    head: f32,
) -> Option<([f32; 2], [[f32; 2]; 2])> {
    let dx = to[0] - from[0];
    let dy = to[1] - from[1];
    let len = length(from, to);
    if len < MIN_SPAN {
        return None;
    }
    // A head longer than the drag would push the shaft past its start and turn
    // the arrow inside out. Shrink short arrows while keeping the proportions.
    let head = head.min(len * 0.8);
    let ux = dx / len;
    let uy = dy / len;
    let px = -uy;
    let py = ux;
    let back = [to[0] - ux * head, to[1] - uy * head];
    let shaft = [to[0] - ux * (head * 0.55), to[1] - uy * (head * 0.55)];
    let wing = head * 0.45;
    Some((
        shaft,
        [
            [back[0] + px * wing, back[1] + py * wing],
            [back[0] - px * wing, back[1] - py * wing],
        ],
    ))
}

/// Builds the sampled spine polyline for an arrow from `from` through `bends` to `to`.
pub(super) fn arrow_spine_points(
    from: [f32; 2],
    bends: &[[f32; 2]],
    to: [f32; 2],
    path: ArrowPath,
) -> Vec<[f32; 2]> {
    if bends.is_empty() {
        return vec![from, to];
    }
    let mut ctrl = Vec::with_capacity(bends.len() + 2);
    ctrl.push(from);
    ctrl.extend_from_slice(bends);
    ctrl.push(to);

    match path {
        ArrowPath::Polyline => ctrl,
        ArrowPath::Curve => {
            if ctrl.len() == 3 {
                // Quadratic Bézier passing through `ctrl[1]` at t = 0.5.
                let p0 = ctrl[0];
                let pm = ctrl[1];
                let p2 = ctrl[2];
                let c = [
                    2.0 * pm[0] - 0.5 * (p0[0] + p2[0]),
                    2.0 * pm[1] - 0.5 * (p0[1] + p2[1]),
                ];
                const STEPS: usize = 24;
                let mut out = Vec::with_capacity(STEPS + 1);
                for i in 0..=STEPS {
                    let t = i as f32 / STEPS as f32;
                    let u = 1.0 - t;
                    out.push([
                        u * u * p0[0] + 2.0 * u * t * c[0] + t * t * p2[0],
                        u * u * p0[1] + 2.0 * u * t * c[1] + t * t * p2[1],
                    ]);
                }
                return out;
            }
            // Centripetal Catmull-Rom spline passing through every waypoint.
            let n = ctrl.len();
            let first_phantom = [
                2.0 * ctrl[0][0] - ctrl[1][0],
                2.0 * ctrl[0][1] - ctrl[1][1],
            ];
            let last_phantom = [
                2.0 * ctrl[n - 1][0] - ctrl[n - 2][0],
                2.0 * ctrl[n - 1][1] - ctrl[n - 2][1],
            ];
            let mut ext = Vec::with_capacity(n + 2);
            ext.push(first_phantom);
            ext.extend_from_slice(&ctrl);
            ext.push(last_phantom);

            const STEPS: usize = 16;
            let mut out = Vec::with_capacity((n - 1) * STEPS + 1);
            out.push(ctrl[0]);
            for seg in 0..(n - 1) {
                let p0 = ext[seg];
                let p1 = ext[seg + 1];
                let p2 = ext[seg + 2];
                let p3 = ext[seg + 3];
                let d01 = length(p0, p1).max(1e-3).sqrt();
                let d12 = length(p1, p2).max(1e-3).sqrt();
                let d23 = length(p2, p3).max(1e-3).sqrt();
                let t0 = 0.0_f32;
                let t1 = t0 + d01;
                let t2 = t1 + d12;
                let t3 = t2 + d23;
                for i in 1..=STEPS {
                    let t = t1 + (t2 - t1) * (i as f32 / STEPS as f32);
                    let lerp = |a: [f32; 2], b: [f32; 2], ta: f32, tb: f32| {
                        let denom = (tb - ta).max(1e-4);
                        let w1 = (tb - t) / denom;
                        let w2 = (t - ta) / denom;
                        [a[0] * w1 + b[0] * w2, a[1] * w1 + b[1] * w2]
                    };
                    let a1 = lerp(p0, p1, t0, t1);
                    let a2 = lerp(p1, p2, t1, t2);
                    let a3 = lerp(p2, p3, t2, t3);
                    let b1 = lerp(a1, a2, t0, t2);
                    let b2 = lerp(a2, a3, t1, t3);
                    out.push(lerp(b1, b2, t1, t2));
                }
            }
            out
        }
    }
}

pub(super) fn polyline_length(points: &[[f32; 2]]) -> f32 {
    points.windows(2).map(|pair| length(pair[0], pair[1])).sum()
}

pub(super) fn points_aabb(points: &[[f32; 2]]) -> (f32, f32, f32, f32) {
    let Some(first) = points.first() else {
        return (0.0, 0.0, 0.0, 0.0);
    };
    let (mut x0, mut y0, mut x1, mut y1) = (first[0], first[1], first[0], first[1]);
    for p in &points[1..] {
        x0 = x0.min(p[0]);
        y0 = y0.min(p[1]);
        x1 = x1.max(p[0]);
        y1 = y1.max(p[1]);
    }
    (x0, y0, x1 - x0, y1 - y0)
}

fn point_from_start(points: &[[f32; 2]], dist: f32) -> [f32; 2] {
    if points.is_empty() {
        return [0.0, 0.0];
    }
    if dist <= 0.0 || points.len() == 1 {
        return points[0];
    }
    let mut rem = dist;
    for pair in points.windows(2) {
        let seg = length(pair[0], pair[1]);
        if seg >= rem && seg > 1e-5 {
            let t = rem / seg;
            return [
                pair[0][0] + (pair[1][0] - pair[0][0]) * t,
                pair[0][1] + (pair[1][1] - pair[0][1]) * t,
            ];
        }
        rem -= seg;
    }
    points.last().copied().unwrap_or([0.0, 0.0])
}

fn point_from_end(points: &[[f32; 2]], dist: f32) -> [f32; 2] {
    let total = polyline_length(points);
    point_from_start(points, (total - dist).max(0.0))
}

fn trim_polyline(points: &[[f32; 2]], trim_start: f32, trim_end: f32) -> Vec<[f32; 2]> {
    let total = polyline_length(points);
    let start_d = trim_start.max(0.0);
    let end_d = (total - trim_end.max(0.0)).max(start_d);
    if points.len() < 2 || end_d - start_d < 1e-4 {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(points.len());
    out.push(point_from_start(points, start_d));
    let mut acc = 0.0_f32;
    for pair in points.windows(2) {
        let seg = length(pair[0], pair[1]);
        let next_acc = acc + seg;
        if next_acc > start_d + 1e-4 && next_acc < end_d - 1e-4 {
            out.push(pair[1]);
        }
        acc = next_acc;
    }
    out.push(point_from_start(points, end_d));
    out
}

fn arrow_head_wings(
    tip: [f32; 2],
    ref_pt: [f32; 2],
    head_len: f32,
) -> Option<([f32; 2], [[f32; 2]; 2])> {
    let len = length(ref_pt, tip);
    if len < 1e-4 {
        return None;
    }
    let ux = (tip[0] - ref_pt[0]) / len;
    let uy = (tip[1] - ref_pt[1]) / len;
    let px = -uy;
    let py = ux;
    let back = [tip[0] - ux * head_len, tip[1] - uy * head_len];
    let wing = head_len * 0.45;
    Some((
        tip,
        [
            [back[0] + px * wing, back[1] + py * wing],
            [back[0] - px * wing, back[1] - py * wing],
        ],
    ))
}

pub(super) fn spine_end_head(
    spine: &[[f32; 2]],
    head_len: f32,
) -> Option<([f32; 2], [[f32; 2]; 2])> {
    if spine.len() < 2 {
        return None;
    }
    let tip = *spine.last()?;
    arrow_head_wings(tip, point_from_end(spine, head_len.max(MIN_SPAN)), head_len)
}

pub(super) fn spine_start_head(
    spine: &[[f32; 2]],
    head_len: f32,
) -> Option<([f32; 2], [[f32; 2]; 2])> {
    if spine.len() < 2 {
        return None;
    }
    arrow_head_wings(
        spine[0],
        point_from_start(spine, head_len.max(MIN_SPAN)),
        head_len,
    )
}

/// Filled tapered arrow polygon along an arbitrary straight or curved spine.
fn tapered_spine_polygon(spine: &[[f32; 2]], width: f32) -> Option<Vec<[f32; 2]>> {
    let total_len = polyline_length(spine);
    if total_len < MIN_SPAN || spine.len() < 2 {
        return None;
    }
    let tip = *spine.last()?;
    let head = (arrow_head(width) * 1.15).min(total_len * 0.8);
    let wing = head * 0.48;
    let neck_dist = head * 0.72;
    let tail_half = (width * 0.16).max(0.6);
    let neck_half = (width * 0.58).max(1.5).min(wing * 0.75);

    let ref_pt = point_from_end(spine, head.max(MIN_SPAN));
    let dir_len = length(ref_pt, tip);
    if dir_len < 1e-4 {
        return None;
    }
    let hux = (tip[0] - ref_pt[0]) / dir_len;
    let huy = (tip[1] - ref_pt[1]) / dir_len;
    let hpx = -huy;
    let hpy = hux;
    let base = [tip[0] - hux * head, tip[1] - huy * head];

    let body = trim_polyline(spine, 0.0, neck_dist);
    let body_len = polyline_length(&body).max(1e-4);
    let mut left_side = Vec::with_capacity(body.len() + 2);
    let mut right_side = Vec::with_capacity(body.len() + 2);

    if body.len() >= 2 {
        let mut acc = 0.0_f32;
        for i in 0..body.len() {
            if i > 0 {
                acc += length(body[i - 1], body[i]);
            }
            let t = (acc / body_len).clamp(0.0, 1.0);
            let half = tail_half + (neck_half - tail_half) * t;
            let (dx, dy) = if i == 0 {
                (body[1][0] - body[0][0], body[1][1] - body[0][1])
            } else if i + 1 == body.len() {
                (body[i][0] - body[i - 1][0], body[i][1] - body[i - 1][1])
            } else {
                (
                    body[i + 1][0] - body[i - 1][0],
                    body[i + 1][1] - body[i - 1][1],
                )
            };
            let nlen = dx.hypot(dy);
            let (px, py) = if nlen > 1e-4 {
                (-dy / nlen, dx / nlen)
            } else {
                (hpx, hpy)
            };
            left_side.push([body[i][0] + px * half, body[i][1] + py * half]);
            right_side.push([body[i][0] - px * half, body[i][1] - py * half]);
        }
    } else {
        let start = spine[0];
        left_side.push([start[0] + hpx * tail_half, start[1] + hpy * tail_half]);
        right_side.push([start[0] - hpx * tail_half, start[1] - hpy * tail_half]);
    }

    let mut poly = Vec::with_capacity(left_side.len() + right_side.len() + 3);
    poly.extend(left_side);
    poly.push([base[0] + hpx * wing, base[1] + hpy * wing]);
    poly.push(tip);
    poly.push([base[0] - hpx * wing, base[1] - hpy * wing]);
    poly.extend(right_side.into_iter().rev());
    Some(poly)
}

/// Splits a polyline into alternating drawn dash segments so GPUI live
/// rendering and tiny-skia export produce identical dashes.
pub(super) fn dashed_segments(points: &[[f32; 2]], dash: f32, gap: f32) -> Vec<([f32; 2], [f32; 2])> {
    let dash = dash.max(1.0);
    let gap = gap.max(1.0);
    let mut out = Vec::new();
    let mut drawing = true;
    let mut remaining = dash;
    for pair in points.windows(2) {
        let mut a = pair[0];
        let b = pair[1];
        let mut seg_len = length(a, b);
        if seg_len < 1e-4 {
            continue;
        }
        let ux = (b[0] - a[0]) / seg_len;
        let uy = (b[1] - a[1]) / seg_len;
        while seg_len > 1e-4 {
            let step = seg_len.min(remaining);
            let next = [a[0] + ux * step, a[1] + uy * step];
            if drawing {
                out.push((a, next));
            }
            a = next;
            seg_len -= step;
            remaining -= step;
            if remaining <= 1e-4 {
                drawing = !drawing;
                remaining = if drawing { dash } else { gap };
            }
        }
    }
    out
}
