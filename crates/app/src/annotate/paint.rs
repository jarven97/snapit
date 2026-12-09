use std::ops::Range;

use gpui_kit::{
    App, Bounds, Hsla, PathBuilder, Pixels, Point, SharedString, TextRun, Window, fill, font,
    point, px, rgb, size,
};

use snapit_store::PenStyle;

use super::line::paint_gpui_line;
use super::loupe::paint_gpui_loupe;
use super::paint_arrow::paint_gpui_arrow;
use super::rect::paint_gpui_rect_styled;
use super::shape::pen_stroke_width;
use super::spotlight::{SpotlightItem, paint_gpui_spotlights};
use super::step::paint_gpui_step_styled;
use super::text::paint_gpui_text_styled;
#[cfg(test)]
use super::text::styled_text_runs;
use super::mosaic::*;
use super::mosaic_blur::mosaic_styled_blocks;
use super::{HANDLE_SIZE, Layer, Shape, utf16_range_to_byte};

#[allow(dead_code)]
pub(crate) fn paint_layer(
    layer: &Layer,
    origin: Point<Pixels>,
    scale: f32,
    source: Option<MosaicSource<'_>>,
    mosaics: &mut MosaicCache,
    window: &mut Window,
    cx: &mut App,
) {
    paint_layer_zoomed(layer, origin, scale, 1.0, source, mosaics, window, cx);
}

#[allow(dead_code, clippy::too_many_arguments)]
pub(crate) fn paint_layer_zoomed(
    layer: &Layer,
    origin: Point<Pixels>,
    scale: f32,
    zoom: f32,
    source: Option<MosaicSource<'_>>,
    mosaics: &mut MosaicCache,
    window: &mut Window,
    cx: &mut App,
) {
    paint_layer_zoomed_clipped(
        layer,
        origin,
        scale,
        zoom,
        [
            f32::NEG_INFINITY,
            f32::NEG_INFINITY,
            f32::INFINITY,
            f32::INFINITY,
        ],
        source,
        mosaics,
        window,
        cx,
    );
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn paint_layer_zoomed_clipped(
    layer: &Layer,
    origin: Point<Pixels>,
    scale: f32,
    zoom: f32,
    clip: [f32; 4],
    source: Option<MosaicSource<'_>>,
    mosaics: &mut MosaicCache,
    window: &mut Window,
    cx: &mut App,
) {
    let zoom = if zoom.is_finite() && zoom > 0.0 {
        zoom
    } else {
        1.0
    };
    let z = |p: [f32; 2]| [p[0] * zoom, p[1] * zoom];
    // Full-resolution sources predate the explicit preview ratio and inherit
    // the capture's layout scale. Downscaled tile sources already carry the
    // correct `tile.width * layout_scale / snapshot.width` ratio.
    let source = source.map(|source| source.for_paint(scale));
    let typing = layer.is_typing();
    // Only the draft can be last, and only a draft ever gets a caret; skip
    // counting the shapes when nothing is being typed.
    let last = if typing {
        layer.visible().count().saturating_sub(1)
    } else {
        usize::MAX
    };
    let spotlights: Vec<SpotlightItem> = layer
        .visible()
        .filter_map(|shape| match shape {
            Shape::Spotlight {
                from,
                to,
                spotlight_style,
                style,
            } => Some(SpotlightItem {
                from: *from,
                to: *to,
                style: *spotlight_style,
                opacity_pct: style.size,
            }),
            _ => None,
        })
        .collect();
    if !spotlights.is_empty() {
        paint_gpui_spotlights(window, origin, zoom, clip, &spotlights, mosaics);
    }
    for (ix, shape) in layer.visible().enumerate() {
        if !shape.intersects(clip) {
            continue;
        }
        match shape {
            Shape::Rect {
                from,
                to,
                rect_style,
                style,
            } => {
                let mut scaled = *style;
                scaled.size *= zoom;
                paint_gpui_rect_styled(window, origin, z(*from), z(*to), *rect_style, scaled);
            }
            Shape::Arrow {
                from,
                to,
                bends,
                arrow_style,
                arrow_path,
                style,
            } => {
                let mut scaled = *style;
                scaled.size *= zoom;
                if bends.is_empty() {
                    paint_gpui_arrow(
                        window,
                        origin,
                        z(*from),
                        &[],
                        z(*to),
                        *arrow_style,
                        *arrow_path,
                        scaled,
                    );
                } else {
                    let scaled_bends: Vec<[f32; 2]> = bends.iter().map(|pt| z(*pt)).collect();
                    paint_gpui_arrow(
                        window,
                        origin,
                        z(*from),
                        &scaled_bends,
                        z(*to),
                        *arrow_style,
                        *arrow_path,
                        scaled,
                    );
                }
            }
            Shape::Line {
                from,
                to,
                bends,
                line_style,
                arrow_path,
                style,
            } => {
                let mut scaled = *style;
                scaled.size *= zoom;
                if bends.is_empty() {
                    paint_gpui_line(
                        window,
                        cx,
                        origin,
                        z(*from),
                        &[],
                        z(*to),
                        *line_style,
                        *arrow_path,
                        scale,
                        zoom,
                        scaled,
                    );
                } else {
                    let scaled_bends: Vec<[f32; 2]> = bends.iter().map(|pt| z(*pt)).collect();
                    paint_gpui_line(
                        window,
                        cx,
                        origin,
                        z(*from),
                        &scaled_bends,
                        z(*to),
                        *line_style,
                        *arrow_path,
                        scale,
                        zoom,
                        scaled,
                    );
                }
            }
            Shape::Pen {
                points,
                pen_style,
                style,
            } => {
                let mut color = rgb(style.color);
                if *pen_style != PenStyle::Normal {
                    color.a = 0.38;
                }
                paint_gpui_pen(
                    window,
                    origin,
                    points,
                    zoom,
                    px(pen_stroke_width(*pen_style, style.size) * zoom),
                    color,
                );
            }
            Shape::Mosaic {
                from,
                to,
                points,
                mosaic_style,
                style,
            } => {
                if let Some(source) = source {
                    let (x, y, w, h) = shape.bounds();
                    let left = x.max(clip[0]);
                    let top = y.max(clip[1]);
                    let right = (x + w).min(clip[2]);
                    let bottom = (y + h).min(clip[3]);
                    if right <= left || bottom <= top {
                        continue;
                    }
                    let clip_band = quantize_mosaic_clip(clip);
                    let key = MosaicKey::new_styled(
                        ix,
                        *from,
                        *to,
                        points,
                        *mosaic_style as u8,
                        style.size,
                        scale,
                        clip_band,
                        source,
                    );
                    let blocks = mosaics.blocks(key, || {
                        mosaic_styled_blocks(
                            *from,
                            *to,
                            points,
                            *mosaic_style,
                            style.size,
                            source,
                            clip_band,
                        )
                    });
                    paint_gpui_mosaic_zoomed(window, origin, &blocks, zoom);
                }
            }
            Shape::Text {
                at,
                text,
                text_style,
                text_font,
                style,
            } => {
                let mut scaled = *style;
                scaled.size *= zoom;
                let active_draft = typing && ix == last;
                let marked = if active_draft {
                    layer.marked_byte_range()
                } else {
                    None
                };
                paint_gpui_text_styled(
                    window,
                    cx,
                    origin,
                    z(*at),
                    text,
                    *text_style,
                    *text_font,
                    marked,
                    active_draft,
                    scaled,
                );
            }
            Shape::Step {
                at,
                number,
                step_style,
                tail,
                style,
            } => {
                let mut scaled = *style;
                scaled.size *= zoom;
                paint_gpui_step_styled(
                    window,
                    cx,
                    origin,
                    z(*at),
                    *number,
                    *step_style,
                    tail.map(z),
                    scaled,
                );
            }
            Shape::Spotlight { .. } => {}
            Shape::Loupe {
                source: src_pt,
                lens,
                style,
            } => {
                paint_gpui_loupe(
                    window, origin, *src_pt, *lens, style.size, zoom, source, *style, mosaics,
                );
            }
        }
    }
    // The picked annotation gets a live-only outline; `bake` never sees it.
    // Shapes that already show their own bounds skip it to avoid a second
    // rectangle on top of the drawing.
    let picked = layer.shows_pick();
    if picked
        && let Some(shape) = layer
            .selected
            .and_then(|ix| layer.shapes.get(ix))
            .filter(|shape| shape.shows_bounds_outline() && shape.intersects(clip))
    {
        let (x, y, w, h) = shape.bounds();
        let outline = Bounds::new(
            point(origin.x + px(x * zoom), origin.y + px(y * zoom)),
            size(px(w * zoom), px(h * zoom)),
        );
        stroke_gpui_box(window, outline, rgb(0x3B82F6), px(1.));
    }
    // Grab points for the second-pass edit; live only, like the outline. Only
    // a picked shape has any, so this doubles as the pick check.
    let handles = layer.selected_handles();
    if !handles.is_empty() {
        for (kind, at) in handles {
            if at[0] < clip[0] || at[0] > clip[2] || at[1] < clip[1] || at[1] > clip[3] {
                continue;
            }
            let center = point(origin.x + px(at[0] * zoom), origin.y + px(at[1] * zoom));
            if kind.is_bend() {
                let r = px(HANDLE_SIZE * 0.55);
                let outer = Bounds::new(point(center.x - r, center.y - r), size(r * 2., r * 2.));
                let inner_r = px((HANDLE_SIZE * 0.55 - 1.5).max(1.5));
                let inner = Bounds::new(
                    point(center.x - inner_r, center.y - inner_r),
                    size(inner_r * 2., inner_r * 2.),
                );
                window.paint_quad(fill(outer, rgb(0x3B82F6)).corner_radii(r));
                window.paint_quad(fill(inner, rgb(0xFFFFFF)).corner_radii(inner_r));
            } else {
                let box_ = Bounds::new(
                    point(
                        center.x - px(HANDLE_SIZE / 2.0),
                        center.y - px(HANDLE_SIZE / 2.0),
                    ),
                    size(px(HANDLE_SIZE), px(HANDLE_SIZE)),
                );
                window.paint_quad(fill(box_, rgb(0xFFFFFF)));
                stroke_gpui_box(window, box_, rgb(0x3B82F6), px(1.));
            }
        }
    }
    // While placing a multi-bend arrow, show placed anchor waypoints clearly.
    if layer.is_drawing_multi_arrow()
        && let Some(Shape::Arrow { from, bends, .. } | Shape::Line { from, bends, .. }) = layer.draft.as_ref()
    {
        for at in std::iter::once(from).chain(bends.iter()) {
            if at[0] < clip[0] || at[0] > clip[2] || at[1] < clip[1] || at[1] > clip[3] {
                continue;
            }
            let center = point(origin.x + px(at[0] * zoom), origin.y + px(at[1] * zoom));
            let r = px(HANDLE_SIZE * 0.5);
            let outer = Bounds::new(point(center.x - r, center.y - r), size(r * 2., r * 2.));
            let inner_r = px((HANDLE_SIZE * 0.5 - 1.5).max(1.5));
            let inner = Bounds::new(
                point(center.x - inner_r, center.y - inner_r),
                size(inner_r * 2., inner_r * 2.),
            );
            window.paint_quad(fill(outer, rgb(0x3B82F6)).corner_radii(r));
            window.paint_quad(fill(inner, rgb(0xFFFFFF)).corner_radii(inner_r));
        }
    }
}

/// Live-only rectangle outline, shared by the picked-shape highlight and the
/// text editing frame. Neither is part of the baked screenshot.
pub(super) fn stroke_gpui_box(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    color: gpui_kit::Rgba,
    width: Pixels,
) {
    let mut path = PathBuilder::stroke(width);
    path.move_to(bounds.origin);
    path.line_to(point(bounds.origin.x + bounds.size.width, bounds.origin.y));
    path.line_to(point(
        bounds.origin.x + bounds.size.width,
        bounds.origin.y + bounds.size.height,
    ));
    path.line_to(point(bounds.origin.x, bounds.origin.y + bounds.size.height));
    path.close();
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

/// Editing frame around the in-progress text. Its width comes from the shaped
/// line, so CJK glyphs, emoji and an empty draft all fit; the extra room on
/// the right leaves space for the caret.
pub(super) fn text_edit_box(pos: Point<Pixels>, text_width: Pixels, font_size: Pixels) -> Bounds<Pixels> {
    let pad = px(4.);
    let width = px(text_width.as_f32().max(6.0)) + pad * 2. + px(2.);
    let height = font_size * 1.25 + pad * 2.;
    Bounds::new(point(pos.x - pad, pos.y - pad), size(width, height))
}

#[allow(clippy::too_many_arguments)]
fn paint_gpui_pen(
    window: &mut Window,
    origin: Point<Pixels>,
    points: &[[f32; 2]],
    zoom: f32,
    stroke: Pixels,
    color: gpui_kit::Rgba,
) {
    let scaled = |pt: [f32; 2]| [pt[0] * zoom, pt[1] * zoom];
    match points {
        [] => {}
        [only] => {
            let r = stroke / 2.;
            let center = gpui_pt(origin, scaled(*only));
            window.paint_quad(
                fill(
                    Bounds::new(point(center.x - r, center.y - r), size(r * 2., r * 2.)),
                    color,
                )
                .corner_radii(r),
            );
        }
        points => {
            let mut builder = PathBuilder::stroke(stroke);
            builder.move_to(gpui_pt(origin, scaled(points[0])));
            for point in &points[1..] {
                builder.line_to(gpui_pt(origin, scaled(*point)));
            }
            if let Ok(path) = builder.build() {
                window.paint_path(path, color);
            }
        }
    }
}

pub fn draft_text_bounds_for_range(
    layer: &Layer,
    range_utf16: Range<usize>,
    origin: Point<Pixels>,
    zoom: f32,
    window: &Window,
) -> Option<Bounds<Pixels>> {
    let at = layer.draft_origin()?;
    let text = layer.draft_text()?;
    let style = layer.draft_style()?;
    let zoom = if zoom.is_finite() && zoom > 0.0 {
        zoom
    } else {
        1.0
    };
    let font_size = px(style.size * zoom);
    let line_height = font_size * 1.25;
    let base = point(origin.x + px(at[0] * zoom), origin.y + px(at[1] * zoom));
    if text.is_empty() {
        return Some(Bounds::new(base, size(px(1.), line_height)));
    }
    let byte_range = utf16_range_to_byte(text, range_utf16);
    let run = TextRun {
        len: text.len(),
        font: font(".SystemUIFont"),
        color: Hsla::from(rgb(style.color)),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = window.text_system().shape_line(
        SharedString::from(text.to_string()),
        font_size,
        &[run],
        None,
    );
    let start_x = line.x_for_index(byte_range.start);
    let end_x = line.x_for_index(byte_range.end);
    let width = (end_x - start_x).max(px(1.));
    Some(Bounds::new(
        point(base.x + start_x, base.y),
        size(width, line_height),
    ))
}

#[cfg(test)]
pub(super) fn text_runs(shown: &str, marked: Option<Range<usize>>, color: Hsla) -> Vec<TextRun> {
    styled_text_runs(shown, marked, color, false, super::TextFont::System)
}



pub(super) fn gpui_pt(origin: Point<Pixels>, p: [f32; 2]) -> Point<Pixels> {
    point(origin.x + px(p[0]), origin.y + px(p[1]))
}

/// Paints a compact vector icon of `pen_style` inside `bounds` for toolbars.
pub(crate) fn paint_pen_style_preview(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    pen_style: PenStyle,
    color: gpui_kit::Rgba,
) {
    let w = bounds.size.width.as_f32();
    let h = bounds.size.height.as_f32();
    let pad_x = (w * 0.14).max(2.0);
    let mut draw_color = color;
    let (stroke, pts): (f32, Vec<[f32; 2]>) = match pen_style {
        PenStyle::Normal => (
            1.6,
            vec![
                [pad_x, h * 0.72],
                [w * 0.38, h * 0.28],
                [w * 0.64, h * 0.72],
                [w - pad_x, h * 0.28],
            ],
        ),
        PenStyle::Highlighter => {
            draw_color.a *= 0.45;
            (
                4.6,
                vec![
                    [pad_x, h * 0.68],
                    [w * 0.38, h * 0.34],
                    [w * 0.64, h * 0.68],
                    [w - pad_x, h * 0.34],
                ],
            )
        }
        PenStyle::StraightHighlighter => {
            draw_color.a *= 0.45;
            (4.8, vec![[pad_x, h * 0.5], [w - pad_x, h * 0.5]])
        }
    };
    paint_gpui_pen(window, bounds.origin, &pts, 1.0, px(stroke), draw_color);
}
