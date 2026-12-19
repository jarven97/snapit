//! Click animation presets and particle emitters.

use std::time::Duration;

use crate::ClickEffect;
use crate::click_shapes::{
    distance_to_segment, visit_burst, visit_cross, visit_disc, visit_glow, visit_polygon_outline,
    visit_ring, visit_segment, visit_sparkle,
};

pub const CLICK_DURATION: Duration = Duration::from_millis(450);
pub const CLICK_COLOR: [u8; 3] = [238, 155, 44];
pub const CLICK_PALETTE: [[u8; 3]; 7] = [
    CLICK_COLOR,
    [251, 113, 133],
    [251, 191, 36],
    [56, 189, 248],
    [167, 139, 250],
    [52, 211, 153],
    [255, 248, 225],
];
pub const CLICK_PREVIEW_SIZE: u32 = 64;

/// An in-flight click animation expressed in normalized coordinates relative to
/// the recorded region, for live UI overlays.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ActiveClick {
    /// Horizontal position relative to the recorded region (`0.0..=1.0` inside).
    pub x_ratio: f32,
    /// Vertical position relative to the recorded region (`0.0..=1.0` inside).
    pub y_ratio: f32,
    /// Animation progress in `0.0..=1.0` over [`CLICK_DURATION`].
    pub progress: f64,
}

#[derive(Clone, Copy)]
pub struct ClickCanvas {
    pub width: u32,
    pub height: u32,
    pub center_x: f64,
    pub center_y: f64,
}

impl ClickEffect {
    /// Draw the same geometry the recorder composites, fitted to a 64px card.
    pub fn visit_preview(
        self,
        progress: f64,
        scale: f64,
        visit: impl FnMut(u32, u32, [u8; 3], f64),
    ) {
        self.visit_centered(CLICK_PREVIEW_SIZE, progress, scale, visit);
    }

    /// Draw the click effect centered inside a `size × size` square canvas.
    pub fn visit_centered(
        self,
        size: u32,
        progress: f64,
        scale: f64,
        mut visit: impl FnMut(u32, u32, [u8; 3], f64),
    ) {
        let center = f64::from(size) / 2.0;
        visit_click_effect(
            ClickCanvas {
                width: size,
                height: size,
                center_x: center,
                center_y: center,
            },
            self,
            progress,
            scale,
            &mut visit,
        );
    }
}

pub fn visit_click_effect(
    canvas: ClickCanvas,
    effect: ClickEffect,
    progress: f64,
    scale: f64,
    mut visit: impl FnMut(u32, u32, [u8; 3], f64),
) {
    let progress = progress.clamp(0.0, 1.0);
    let alpha = (1.0 - progress).powf(1.5);
    if alpha <= 0.0 {
        return;
    }
    match effect {
        ClickEffect::Ring => {
            let radius = (12.0 + progress * 16.0) * scale;
            let thickness = (2.0 * scale).max(1.5);
            visit_ring(canvas, radius, thickness, |x, y, coverage| {
                visit(x, y, CLICK_COLOR, coverage * alpha)
            });
        }
        ClickEffect::Dot => {
            let radius = (7.0 + progress * 2.0) * scale;
            visit_disc(canvas, radius, |x, y, coverage| {
                visit(x, y, CLICK_COLOR, coverage * alpha)
            });
        }
        ClickEffect::Outline => {
            let radius = (11.0 + progress * 9.0) * scale;
            let thickness = (2.0 * scale).max(1.5);
            visit_ring(canvas, radius, thickness, |x, y, coverage| {
                visit(x, y, CLICK_COLOR, coverage * alpha)
            });
            visit_disc(canvas, 2.8 * scale, |x, y, coverage| {
                visit(x, y, CLICK_COLOR, coverage * alpha)
            });
        }
        ClickEffect::Cross => {
            let half_length = (7.0 + progress * 12.0) * scale;
            let thickness = (2.5 * scale).max(1.5);
            visit_cross(canvas, half_length, thickness, |x, y, coverage| {
                visit(x, y, CLICK_COLOR, coverage * alpha)
            });
        }
        ClickEffect::Diamond => {
            let radius = (8.0 + progress * 17.0) * scale;
            let points = [
                (canvas.center_x, canvas.center_y - radius),
                (canvas.center_x + radius, canvas.center_y),
                (canvas.center_x, canvas.center_y + radius),
                (canvas.center_x - radius, canvas.center_y),
            ];
            visit_polygon_outline(canvas, &points, (2.0 * scale).max(1.5), |x, y, coverage| {
                visit(x, y, CLICK_COLOR, coverage * alpha)
            });
            visit_disc(canvas, 1.8 * scale, |x, y, coverage| {
                visit(x, y, CLICK_COLOR, coverage * alpha)
            });
        }
        ClickEffect::Corners => {
            let extent = (7.0 + progress * 16.0) * scale;
            let arm = (4.5 * scale).max(2.5);
            let thickness = (1.8 * scale).max(1.3);
            for (sx, sy) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
                let x = canvas.center_x + sx * extent;
                let y = canvas.center_y + sy * extent;
                visit_segment(
                    canvas,
                    x,
                    y,
                    x - sx * arm,
                    y,
                    thickness,
                    |px, py, coverage| visit(px, py, CLICK_COLOR, coverage * alpha),
                );
                visit_segment(
                    canvas,
                    x,
                    y,
                    x,
                    y - sy * arm,
                    thickness,
                    |px, py, coverage| visit(px, py, CLICK_COLOR, coverage * alpha),
                );
            }
        }
        ClickEffect::Burst => {
            let inner = (6.0 + progress * 6.0) * scale;
            let outer = (15.0 + progress * 17.0) * scale;
            let thickness = (2.0 * scale).max(1.5);
            visit_burst(canvas, inner, outer, thickness, |x, y, coverage| {
                visit(x, y, CLICK_COLOR, coverage * alpha)
            });
        }
        ClickEffect::Ripple => {
            let first = progress.min(0.82) / 0.82;
            visit_ring(
                canvas,
                (7.0 + first * 26.0) * scale,
                (1.8 * scale).max(1.3),
                |x, y, coverage| visit(x, y, CLICK_COLOR, coverage * alpha),
            );
            if progress > 0.14 {
                let second = (progress - 0.14) / 0.86;
                visit_ring(
                    canvas,
                    (7.0 + second * 26.0) * scale,
                    (1.5 * scale).max(1.2),
                    |x, y, coverage| visit(x, y, CLICK_PALETTE[3], coverage * alpha * 0.72),
                );
            }
        }
        ClickEffect::Pulse => {
            let radius = (8.5 + (progress * std::f64::consts::PI).sin() * 3.0) * scale;
            visit_disc(canvas, radius, |x, y, coverage| {
                visit(x, y, CLICK_COLOR, coverage * alpha * 0.28)
            });
            visit_ring(
                canvas,
                (12.0 + progress * 12.0) * scale,
                (1.6 * scale).max(1.2),
                |x, y, coverage| visit(x, y, CLICK_COLOR, coverage * alpha * 0.8),
            );
        }
        ClickEffect::Sparkle => {
            let radius = (13.0 + (progress * std::f64::consts::PI).sin() * 10.0) * scale;
            visit_sparkle(canvas, radius, |x, y, coverage| {
                let horizontal = (f64::from(x) + 0.5 - canvas.center_x) / radius.max(0.001);
                let color = mix_color(CLICK_PALETTE[2], CLICK_PALETTE[4], horizontal * 0.5 + 0.5);
                visit(x, y, color, coverage * alpha)
            });
            visit_disc(canvas, 2.2 * scale, |x, y, coverage| {
                visit(x, y, CLICK_PALETTE[6], coverage * alpha)
            });
        }
        ClickEffect::Orbit => {
            let radius = (9.0 + progress * 16.0) * scale;
            let angle = -std::f64::consts::FRAC_PI_2 + progress * std::f64::consts::TAU * 1.35;
            visit_ring(canvas, radius, (0.9 * scale).max(0.8), |x, y, coverage| {
                visit(x, y, CLICK_PALETTE[4], coverage * alpha * 0.24)
            });
            for (index, offset, color) in [
                (0usize, 0.0, CLICK_COLOR),
                (1usize, std::f64::consts::PI, CLICK_PALETTE[3]),
            ] {
                for trail in 0..3 {
                    let trail_angle = angle + offset - trail as f64 * 0.18;
                    let particle = ClickCanvas {
                        center_x: canvas.center_x + trail_angle.cos() * radius,
                        center_y: canvas.center_y + trail_angle.sin() * radius,
                        ..canvas
                    };
                    visit_disc(
                        particle,
                        (2.2 - trail as f64 * 0.45).max(0.8) * scale,
                        |x, y, coverage| {
                            visit(
                                x,
                                y,
                                color,
                                coverage * alpha * (1.0 - trail as f64 * 0.28) / (index + 1) as f64,
                            )
                        },
                    );
                }
            }
            visit_disc(canvas, 1.7 * scale, |x, y, coverage| {
                visit(x, y, CLICK_PALETTE[6], coverage * alpha)
            });
        }
        ClickEffect::Radar => {
            let radius = (8.0 + progress * 25.0) * scale;
            let sweep = -std::f64::consts::FRAC_PI_2 + progress * std::f64::consts::TAU * 1.2;
            visit_ring(canvas, radius, (1.0 * scale).max(0.8), |x, y, coverage| {
                visit(x, y, CLICK_PALETTE[3], coverage * alpha * 0.35)
            });
            visit_disc(canvas, radius, |x, y, coverage| {
                let dx = f64::from(x) + 0.5 - canvas.center_x;
                let dy = f64::from(y) + 0.5 - canvas.center_y;
                let angle = dy.atan2(dx);
                let difference = (angle - sweep + std::f64::consts::PI)
                    .rem_euclid(std::f64::consts::TAU)
                    - std::f64::consts::PI;
                let difference = difference.abs();
                let wedge = (0.42 - difference).clamp(0.0, 1.0);
                let color = mix_color(CLICK_COLOR, CLICK_PALETTE[3], progress);
                visit(x, y, color, coverage * wedge * alpha * 0.48)
            });
            visit_segment(
                canvas,
                canvas.center_x,
                canvas.center_y,
                canvas.center_x + sweep.cos() * radius,
                canvas.center_y + sweep.sin() * radius,
                (1.3 * scale).max(1.0),
                |x, y, coverage| visit(x, y, CLICK_COLOR, coverage * alpha * 0.85),
            );
            let head = ClickCanvas {
                center_x: canvas.center_x + sweep.cos() * radius,
                center_y: canvas.center_y + sweep.sin() * radius,
                ..canvas
            };
            visit_disc(head, 2.0 * scale, |x, y, coverage| {
                visit(x, y, CLICK_PALETTE[6], coverage * alpha)
            });
        }
        ClickEffect::Firework => visit_firework(canvas, progress, scale, alpha, &mut visit),
        ClickEffect::Comet => visit_comet(canvas, progress, scale, alpha, &mut visit),
        ClickEffect::Confetti => visit_confetti(canvas, progress, scale, alpha, &mut visit),
        ClickEffect::Stardust => visit_stardust(canvas, progress, scale, alpha, &mut visit),
        ClickEffect::Rocket => visit_rocket(canvas, progress, scale, alpha, &mut visit),
        ClickEffect::Bloom => visit_glow(
            canvas,
            (11.0 + progress * 29.0) * scale,
            [CLICK_PALETTE[6], CLICK_PALETTE[4], CLICK_PALETTE[3]],
            alpha,
            &mut visit,
        ),
        ClickEffect::Aurora => {
            let colors = [CLICK_PALETTE[3], CLICK_PALETTE[4], CLICK_PALETTE[1]];
            visit_ring(
                canvas,
                (11.0 + progress * 20.0) * scale,
                (4.5 * scale).max(2.0),
                |x, y, coverage| {
                    let color = angular_color(canvas, x, y, &colors);
                    visit(x, y, color, coverage * alpha * 0.72)
                },
            );
        }
        ClickEffect::Prism => {
            let colors = [CLICK_PALETTE[2], CLICK_PALETTE[1], CLICK_PALETTE[3]];
            visit_disc(canvas, (7.0 + progress * 5.0) * scale, |x, y, coverage| {
                let color = angular_color(canvas, x, y, &colors);
                visit(x, y, color, coverage * alpha * 0.46)
            });
            visit_disc(canvas, 2.2 * scale, |x, y, coverage| {
                visit(x, y, CLICK_PALETTE[6], coverage * alpha)
            });
        }
        ClickEffect::Nebula => {
            let angle = progress * 1.4;
            let spread = (3.0 + progress * 7.0) * scale;
            for (offset, colors) in [
                (0.0, [CLICK_PALETTE[6], CLICK_PALETTE[4], CLICK_PALETTE[3]]),
                (
                    std::f64::consts::TAU / 3.0,
                    [CLICK_PALETTE[1], CLICK_PALETTE[4], CLICK_PALETTE[6]],
                ),
                (
                    std::f64::consts::TAU * 2.0 / 3.0,
                    [CLICK_PALETTE[3], CLICK_PALETTE[1], CLICK_PALETTE[2]],
                ),
            ] {
                let cloud = ClickCanvas {
                    center_x: canvas.center_x + (angle + offset).cos() * spread,
                    center_y: canvas.center_y + (angle + offset).sin() * spread,
                    ..canvas
                };
                visit_glow(
                    cloud,
                    (13.0 + progress * 20.0) * scale,
                    colors,
                    alpha * 0.72,
                    &mut visit,
                );
            }
            visit_disc(canvas, 1.8 * scale, |x, y, coverage| {
                visit(x, y, CLICK_PALETTE[6], coverage * alpha)
            });
        }
        ClickEffect::Rainbow => {
            let colors = [
                CLICK_PALETTE[1],
                CLICK_PALETTE[2],
                CLICK_PALETTE[5],
                CLICK_PALETTE[3],
                CLICK_PALETTE[4],
                CLICK_PALETTE[6],
            ];
            visit_ring(
                canvas,
                (10.0 + progress * 21.0) * scale,
                (4.0 * scale).max(2.2),
                |x, y, coverage| {
                    let color = angular_color(canvas, x, y, &colors);
                    visit(x, y, color, coverage * alpha * 0.78)
                },
            );
            visit_glow(
                canvas,
                (11.0 + progress * 12.0) * scale,
                [CLICK_PALETTE[6], CLICK_PALETTE[4], CLICK_PALETTE[3]],
                alpha * 0.35,
                &mut visit,
            );
        }
    }
}

pub(super) fn mix_color(first: [u8; 3], second: [u8; 3], amount: f64) -> [u8; 3] {
    let amount = amount.clamp(0.0, 1.0);
    std::array::from_fn(|channel| {
        (f64::from(first[channel]) * (1.0 - amount) + f64::from(second[channel]) * amount).round()
            as u8
    })
}

fn palette_color(colors: &[[u8; 3]], position: f64) -> [u8; 3] {
    let scaled = position.rem_euclid(1.0) * colors.len() as f64;
    let index = scaled.floor() as usize % colors.len();
    mix_color(
        colors[index],
        colors[(index + 1) % colors.len()],
        scaled.fract(),
    )
}

fn angular_color(canvas: ClickCanvas, x: u32, y: u32, colors: &[[u8; 3]]) -> [u8; 3] {
    let angle = (f64::from(y) + 0.5 - canvas.center_y).atan2(f64::from(x) + 0.5 - canvas.center_x);
    palette_color(colors, angle / std::f64::consts::TAU + 0.5)
}

fn visit_firework(
    canvas: ClickCanvas,
    progress: f64,
    scale: f64,
    alpha: f64,
    mut visit: impl FnMut(u32, u32, [u8; 3], f64),
) {
    let inner = (5.0 + progress * 4.0) * scale;
    let outer = (15.0 + progress * 18.0) * scale;
    let thickness = (1.8 * scale).max(1.3);
    let left = (canvas.center_x - outer - thickness).floor().max(0.0) as u32;
    let top = (canvas.center_y - outer - thickness).floor().max(0.0) as u32;
    let right = (canvas.center_x + outer + thickness)
        .ceil()
        .min(canvas.width as f64) as u32;
    let bottom = (canvas.center_y + outer + thickness)
        .ceil()
        .min(canvas.height as f64) as u32;
    let colors = [
        CLICK_PALETTE[0],
        CLICK_PALETTE[1],
        CLICK_PALETTE[2],
        CLICK_PALETTE[4],
    ];
    for y in top..bottom {
        for x in left..right {
            let px = f64::from(x) + 0.5;
            let py = f64::from(y) + 0.5;
            let mut nearest = f64::INFINITY;
            let mut ray = 0;
            for index in 0..12 {
                let angle = index as f64 * std::f64::consts::TAU / 12.0 + 0.12;
                let (sin, cos) = angle.sin_cos();
                let distance = distance_to_segment(
                    px,
                    py,
                    canvas.center_x + cos * inner,
                    canvas.center_y + sin * inner,
                    canvas.center_x + cos * outer,
                    canvas.center_y + sin * outer,
                );
                if distance < nearest {
                    nearest = distance;
                    ray = index;
                }
            }
            let coverage = (thickness / 2.0 + 0.5 - nearest).clamp(0.0, 1.0);
            if coverage > 0.0 {
                visit(x, y, colors[ray % colors.len()], coverage * alpha);
            }
        }
    }
    visit_disc(canvas, 2.8 * scale, |x, y, coverage| {
        visit(x, y, CLICK_PALETTE[6], coverage * alpha)
    });
}

fn visit_comet(
    canvas: ClickCanvas,
    progress: f64,
    scale: f64,
    alpha: f64,
    mut visit: impl FnMut(u32, u32, [u8; 3], f64),
) {
    let direction = (0.78_f64, -0.63_f64);
    let colors = [CLICK_PALETTE[3], CLICK_PALETTE[4], CLICK_PALETTE[1]];
    for index in 0..6 {
        let along = (-5.0 + progress * 27.0 - index as f64 * 3.8) * scale;
        let bend = (index as f64 * 0.9).sin() * 1.3 * scale;
        let particle = ClickCanvas {
            center_x: canvas.center_x + direction.0 * along - direction.1 * bend,
            center_y: canvas.center_y + direction.1 * along + direction.0 * bend,
            ..canvas
        };
        let radius = (2.4 - index as f64 * 0.28).max(0.9) * scale;
        let particle_alpha = alpha * (1.0 - index as f64 / 7.0);
        visit_disc(particle, radius, |x, y, coverage| {
            visit(
                x,
                y,
                colors[index % colors.len()],
                coverage * particle_alpha,
            )
        });
    }
}

fn visit_confetti(
    canvas: ClickCanvas,
    progress: f64,
    scale: f64,
    alpha: f64,
    mut visit: impl FnMut(u32, u32, [u8; 3], f64),
) {
    let colors = [
        CLICK_PALETTE[1],
        CLICK_PALETTE[2],
        CLICK_PALETTE[3],
        CLICK_PALETTE[4],
        CLICK_PALETTE[5],
    ];
    for index in 0..14 {
        let angle = index as f64 * std::f64::consts::TAU / 14.0 + 0.18;
        let distance = (8.0 + progress * (13.0 + (index % 3) as f64 * 4.0)) * scale;
        let particle = ClickCanvas {
            center_x: canvas.center_x + angle.cos() * distance,
            center_y: canvas.center_y + angle.sin() * distance,
            ..canvas
        };
        let radius = (1.3 + (index % 3) as f64 * 0.35) * scale;
        visit_disc(particle, radius, |x, y, coverage| {
            visit(
                x,
                y,
                colors[index % colors.len()],
                coverage * alpha * (1.0 - progress * 0.35),
            )
        });
    }
}

fn visit_stardust(
    canvas: ClickCanvas,
    progress: f64,
    scale: f64,
    alpha: f64,
    mut visit: impl FnMut(u32, u32, [u8; 3], f64),
) {
    let colors = [
        CLICK_PALETTE[6],
        CLICK_PALETTE[2],
        CLICK_PALETTE[3],
        CLICK_PALETTE[4],
        CLICK_PALETTE[1],
        CLICK_PALETTE[5],
    ];
    for index in 0..20 {
        let angle = index as f64 * 2.399_963_229_728_653 + progress * 0.45;
        let distance = (3.0 + progress * (11.0 + (index % 5) as f64 * 3.2)) * scale;
        let particle = ClickCanvas {
            center_x: canvas.center_x + angle.cos() * distance,
            center_y: canvas.center_y + angle.sin() * distance,
            ..canvas
        };
        let twinkle = 0.55 + 0.45 * (index as f64 * 1.7 + progress * 18.0).sin();
        let radius = (0.75 + (index % 3) as f64 * 0.35) * scale;
        visit_disc(particle, radius, |x, y, coverage| {
            visit(
                x,
                y,
                colors[index % colors.len()],
                coverage * alpha * twinkle,
            )
        });
    }
}

fn visit_rocket(
    canvas: ClickCanvas,
    progress: f64,
    scale: f64,
    alpha: f64,
    mut visit: impl FnMut(u32, u32, [u8; 3], f64),
) {
    let direction = (0.84_f64, -0.54_f64);
    let along = (-13.0 + progress * 39.0) * scale;
    let head = ClickCanvas {
        center_x: canvas.center_x + direction.0 * along,
        center_y: canvas.center_y + direction.1 * along,
        ..canvas
    };
    let colors = [
        CLICK_PALETTE[6],
        CLICK_PALETTE[2],
        CLICK_COLOR,
        CLICK_PALETTE[1],
    ];
    visit_glow(
        head,
        7.0 * scale,
        [CLICK_PALETTE[6], CLICK_PALETTE[2], CLICK_COLOR],
        alpha * 0.42,
        &mut visit,
    );
    for index in 0..10 {
        let trail = index as f64 * 2.2 * scale;
        let wobble = (index as f64 * 0.85 + progress * 9.0).sin() * 0.65 * scale;
        let particle = ClickCanvas {
            center_x: head.center_x - direction.0 * trail - direction.1 * wobble,
            center_y: head.center_y - direction.1 * trail + direction.0 * wobble,
            ..canvas
        };
        let radius = (2.0 - index as f64 * 0.15).max(0.55) * scale;
        visit_disc(particle, radius, |x, y, coverage| {
            visit(
                x,
                y,
                colors[index % colors.len()],
                coverage * alpha * (1.0 - index as f64 / 11.0),
            )
        });
    }
    visit_disc(head, 2.3 * scale, |x, y, coverage| {
        visit(x, y, CLICK_PALETTE[6], coverage * alpha)
    });
}

