//! Primitive vector rasterizers (rings, discs, rays, polygons, glow) for click effects.

use crate::click_effects::{ClickCanvas, mix_color};

pub(super) fn visit_polygon_outline(
    canvas: ClickCanvas,
    points: &[(f64, f64)],
    thickness: f64,
    mut visit: impl FnMut(u32, u32, f64),
) {
    let left = points.iter().map(|(x, _)| *x).fold(f64::INFINITY, f64::min);
    let top = points.iter().map(|(_, y)| *y).fold(f64::INFINITY, f64::min);
    let right = points
        .iter()
        .map(|(x, _)| *x)
        .fold(f64::NEG_INFINITY, f64::max);
    let bottom = points
        .iter()
        .map(|(_, y)| *y)
        .fold(f64::NEG_INFINITY, f64::max);
    let left = (left - thickness).floor().max(0.0) as u32;
    let top = (top - thickness).floor().max(0.0) as u32;
    let right = (right + thickness).ceil().min(canvas.width as f64) as u32;
    let bottom = (bottom + thickness).ceil().min(canvas.height as f64) as u32;
    for y in top..bottom {
        for x in left..right {
            let px = f64::from(x) + 0.5;
            let py = f64::from(y) + 0.5;
            let mut distance = f64::INFINITY;
            for index in 0..points.len() {
                let (ax, ay) = points[index];
                let (bx, by) = points[(index + 1) % points.len()];
                distance = distance.min(distance_to_segment(px, py, ax, ay, bx, by));
            }
            let coverage = (thickness / 2.0 + 0.5 - distance).clamp(0.0, 1.0);
            if coverage > 0.0 {
                visit(x, y, coverage);
            }
        }
    }
}

pub(super) fn visit_segment(
    canvas: ClickCanvas,
    ax: f64,
    ay: f64,
    bx: f64,
    by: f64,
    thickness: f64,
    mut visit: impl FnMut(u32, u32, f64),
) {
    let left = (ax.min(bx) - thickness).floor().max(0.0) as u32;
    let top = (ay.min(by) - thickness).floor().max(0.0) as u32;
    let right = (ax.max(bx) + thickness).ceil().min(canvas.width as f64) as u32;
    let bottom = (ay.max(by) + thickness).ceil().min(canvas.height as f64) as u32;
    for y in top..bottom {
        for x in left..right {
            let distance =
                distance_to_segment(f64::from(x) + 0.5, f64::from(y) + 0.5, ax, ay, bx, by);
            let coverage = (thickness / 2.0 + 0.5 - distance).clamp(0.0, 1.0);
            if coverage > 0.0 {
                visit(x, y, coverage);
            }
        }
    }
}

pub(super) fn visit_sparkle(canvas: ClickCanvas, radius: f64, mut visit: impl FnMut(u32, u32, f64)) {
    let left = (canvas.center_x - radius - 1.0).floor().max(0.0) as u32;
    let top = (canvas.center_y - radius - 1.0).floor().max(0.0) as u32;
    let right = (canvas.center_x + radius + 1.0)
        .ceil()
        .min(canvas.width as f64) as u32;
    let bottom = (canvas.center_y + radius + 1.0)
        .ceil()
        .min(canvas.height as f64) as u32;
    let points: [(f64, f64); 8] = std::array::from_fn(|index| {
        let angle = -std::f64::consts::FRAC_PI_2 + index as f64 * std::f64::consts::FRAC_PI_4;
        let length = if index % 2 == 0 {
            radius
        } else {
            radius * 0.17
        };
        (
            canvas.center_x + angle.cos() * length,
            canvas.center_y + angle.sin() * length,
        )
    });
    for y in top..bottom {
        for x in left..right {
            let px = f64::from(x) + 0.5;
            let py = f64::from(y) + 0.5;
            let mut edge_distance = f64::INFINITY;
            for index in 0..points.len() {
                let (ax, ay) = points[index];
                let (bx, by) = points[(index + 1) % points.len()];
                edge_distance = edge_distance.min(distance_to_segment(px, py, ax, ay, bx, by));
            }
            let inside = polygon_contains(&points, px, py);
            let coverage = if inside {
                (0.5 + edge_distance).clamp(0.0, 1.0)
            } else {
                (0.5 - edge_distance).clamp(0.0, 1.0)
            };
            if coverage > 0.0 {
                visit(x, y, coverage);
            }
        }
    }
}

fn polygon_contains(points: &[(f64, f64)], x: f64, y: f64) -> bool {
    let mut inside = false;
    for index in 0..points.len() {
        let (ax, ay) = points[index];
        let (bx, by) = points[(index + 1) % points.len()];
        if (ay > y) != (by > y) && x < (bx - ax) * (y - ay) / (by - ay) + ax {
            inside = !inside;
        }
    }
    inside
}

pub(super) fn visit_glow(
    canvas: ClickCanvas,
    radius: f64,
    colors: [[u8; 3]; 3],
    alpha: f64,
    mut visit: impl FnMut(u32, u32, [u8; 3], f64),
) {
    let left = (canvas.center_x - radius).floor().max(0.0) as u32;
    let top = (canvas.center_y - radius).floor().max(0.0) as u32;
    let right = (canvas.center_x + radius).ceil().min(canvas.width as f64) as u32;
    let bottom = (canvas.center_y + radius).ceil().min(canvas.height as f64) as u32;
    for y in top..bottom {
        for x in left..right {
            let distance = ((f64::from(x) + 0.5 - canvas.center_x).powi(2)
                + (f64::from(y) + 0.5 - canvas.center_y).powi(2))
            .sqrt();
            let relative = distance / radius.max(0.001);
            if relative >= 1.0 {
                continue;
            }
            let coverage = (1.0 - relative).powi(2) * alpha * 0.58;
            let color = if relative < 0.35 {
                mix_color(colors[0], colors[1], relative / 0.35)
            } else {
                mix_color(colors[1], colors[2], (relative - 0.35) / 0.65)
            };
            visit(x, y, color, coverage);
        }
    }
}

pub(super) fn visit_ring(
    canvas: ClickCanvas,
    radius: f64,
    thickness: f64,
    mut visit: impl FnMut(u32, u32, f64),
) {
    let left = (canvas.center_x - radius - thickness).floor().max(0.0) as u32;
    let top = (canvas.center_y - radius - thickness).floor().max(0.0) as u32;
    let right = (canvas.center_x + radius + thickness)
        .ceil()
        .min(canvas.width as f64) as u32;
    let bottom = (canvas.center_y + radius + thickness)
        .ceil()
        .min(canvas.height as f64) as u32;
    for y in top..bottom {
        for x in left..right {
            let distance = ((x as f64 + 0.5 - canvas.center_x).powi(2)
                + (y as f64 + 0.5 - canvas.center_y).powi(2))
            .sqrt();
            let coverage = (thickness / 2.0 + 0.5 - (distance - radius).abs()).clamp(0.0, 1.0);
            if coverage > 0.0 {
                visit(x, y, coverage);
            }
        }
    }
}

pub(super) fn visit_disc(canvas: ClickCanvas, radius: f64, mut visit: impl FnMut(u32, u32, f64)) {
    let left = (canvas.center_x - radius - 1.0).floor().max(0.0) as u32;
    let top = (canvas.center_y - radius - 1.0).floor().max(0.0) as u32;
    let right = (canvas.center_x + radius + 1.0)
        .ceil()
        .min(canvas.width as f64) as u32;
    let bottom = (canvas.center_y + radius + 1.0)
        .ceil()
        .min(canvas.height as f64) as u32;
    for y in top..bottom {
        for x in left..right {
            let distance = ((x as f64 + 0.5 - canvas.center_x).powi(2)
                + (y as f64 + 0.5 - canvas.center_y).powi(2))
            .sqrt();
            let coverage = (radius + 0.5 - distance).clamp(0.0, 1.0);
            if coverage > 0.0 {
                visit(x, y, coverage);
            }
        }
    }
}

pub(super) fn visit_cross(
    canvas: ClickCanvas,
    half_length: f64,
    thickness: f64,
    mut visit: impl FnMut(u32, u32, f64),
) {
    let left = (canvas.center_x - half_length - thickness).floor().max(0.0) as u32;
    let top = (canvas.center_y - half_length - thickness).floor().max(0.0) as u32;
    let right = (canvas.center_x + half_length + thickness)
        .ceil()
        .min(canvas.width as f64) as u32;
    let bottom = (canvas.center_y + half_length + thickness)
        .ceil()
        .min(canvas.height as f64) as u32;
    for y in top..bottom {
        for x in left..right {
            let dx = (x as f64 + 0.5 - canvas.center_x).abs();
            let dy = (y as f64 + 0.5 - canvas.center_y).abs();
            let horizontal = if dx <= half_length {
                dy
            } else {
                (dx - half_length).hypot(dy)
            };
            let vertical = if dy <= half_length {
                dx
            } else {
                (dy - half_length).hypot(dx)
            };
            let coverage = (thickness / 2.0 + 0.5 - horizontal.min(vertical)).clamp(0.0, 1.0);
            if coverage > 0.0 {
                visit(x, y, coverage);
            }
        }
    }
}

pub(super) fn visit_burst(
    canvas: ClickCanvas,
    inner: f64,
    outer: f64,
    thickness: f64,
    mut visit: impl FnMut(u32, u32, f64),
) {
    let left = (canvas.center_x - outer - thickness).floor().max(0.0) as u32;
    let top = (canvas.center_y - outer - thickness).floor().max(0.0) as u32;
    let right = (canvas.center_x + outer + thickness)
        .ceil()
        .min(canvas.width as f64) as u32;
    let bottom = (canvas.center_y + outer + thickness)
        .ceil()
        .min(canvas.height as f64) as u32;
    let directions: [(f64, f64); 8] = std::array::from_fn(|ray| {
        let angle = ray as f64 * std::f64::consts::FRAC_PI_4;
        let (sin, cos) = angle.sin_cos();
        (sin, cos)
    });
    for y in top..bottom {
        for x in left..right {
            let px = x as f64 + 0.5;
            let py = y as f64 + 0.5;
            let mut distance = f64::INFINITY;
            for (sin, cos) in directions {
                distance = distance.min(distance_to_segment(
                    px,
                    py,
                    canvas.center_x + cos * inner,
                    canvas.center_y + sin * inner,
                    canvas.center_x + cos * outer,
                    canvas.center_y + sin * outer,
                ));
            }
            let coverage = (thickness / 2.0 + 0.5 - distance).clamp(0.0, 1.0);
            if coverage > 0.0 {
                visit(x, y, coverage);
            }
        }
    }
}

pub(super) fn distance_to_segment(px: f64, py: f64, ax: f64, ay: f64, bx: f64, by: f64) -> f64 {
    let vx = bx - ax;
    let vy = by - ay;
    let wx = px - ax;
    let wy = py - ay;
    let t = ((wx * vx + wy * vy) / (vx * vx + vy * vy)).clamp(0.0, 1.0);
    (wx - t * vx).hypot(wy - t * vy)
}

