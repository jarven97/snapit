//! Styled step/sequence badges (numbers, letters, draggable callout tails) and preview icons.

use gpui_kit::{
    App, Bounds, PathBuilder, Pixels, Point, SharedString, TextAlign, TextRun, Window, fill, font,
    point, px, rgb, size,
};
use snapit_store::StepStyle;
use tiny_skia::{FillRule, Paint as SkiaPaint, PathBuilder as SkiaPath, Pixmap, Transform};

use super::geom::length;
use super::paint::gpui_pt;
use super::raster::rgba;
use super::raster_text::draw_label;
use super::{Style, WHITE};

pub(super) fn default_callout_tail(at: [f32; 2], radius: f32) -> [f32; 2] {
    [at[0] + radius * 1.9, at[1] + radius * 1.35]
}

/// Computes the filled callout pointer triangle from circle `(at, radius)` to `tip`.
pub(super) fn tail_triangle(at: [f32; 2], radius: f32, tip: [f32; 2]) -> Option<[[f32; 2]; 3]> {
    let dist = length(at, tip);
    if dist <= radius * 1.05 {
        return None;
    }
    let dx = (tip[0] - at[0]) / dist;
    let dy = (tip[1] - at[1]) / dist;
    let nx = -dy;
    let ny = dx;
    let base_half = (radius * 0.44).max(3.0);
    let base_dist = (radius * 0.65).min(dist * 0.5);
    let bx = at[0] + dx * base_dist;
    let by = at[1] + dy * base_dist;
    Some([
        tip,
        [bx + nx * base_half, by + ny * base_half],
        [bx - nx * base_half, by - ny * base_half],
    ])
}

#[allow(clippy::too_many_arguments)]
pub(super) fn paint_gpui_step_styled(
    window: &mut Window,
    cx: &mut App,
    origin: Point<Pixels>,
    at: [f32; 2],
    number: u32,
    step_style: StepStyle,
    tail: Option<[f32; 2]>,
    style: Style,
) {
    let r = px(style.size);
    let color = rgb(style.color);
    if let Some(tip) = tail
        && let Some(tri) = tail_triangle(at, style.size, tip)
    {
        let mut pb = PathBuilder::fill();
        pb.move_to(gpui_pt(origin, tri[0]));
        pb.line_to(gpui_pt(origin, tri[1]));
        pb.line_to(gpui_pt(origin, tri[2]));
        pb.close();
        if let Ok(path) = pb.build() {
            window.paint_path(path, color);
        }
    }
    let center = gpui_pt(origin, at);
    let bounds = Bounds::new(point(center.x - r, center.y - r), size(r * 2., r * 2.));
    window.paint_quad(fill(bounds, color).corner_radii(r));
    let label = step_style.format_label(number);
    let run = TextRun {
        len: label.len(),
        font: font(".SystemUIFont").bold(),
        color: rgb(0xFFFFFF).into(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let font_size = px((style.size * 0.9).max(8.0));
    let line = window
        .text_system()
        .shape_line(SharedString::from(label), font_size, &[run], None);
    let line_height = line.ascent + line.descent;
    let cap_height = line
        .runs
        .first()
        .map(|run| window.text_system().cap_height(run.font_id, font_size))
        .filter(|height| *height > px(0.))
        .unwrap_or(font_size * 0.72);
    let text_origin = point(
        center.x - line.width() / 2.,
        center.y + cap_height / 2. - line.ascent,
    );
    let _ = line.paint(text_origin, line_height, TextAlign::Left, None, window, cx);
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_step_styled(
    pixmap: &mut Pixmap,
    at: [f32; 2],
    number: u32,
    step_style: StepStyle,
    tail: Option<[f32; 2]>,
    scale: f32,
    radius: f32,
    color: u32,
) {
    let [r_c, g_c, b_c, a_c] = rgba(color);
    let mut paint = SkiaPaint::default();
    paint.set_color_rgba8(r_c, g_c, b_c, a_c);
    paint.anti_alias = true;

    if let Some(tip) = tail
        && let Some(tri) = tail_triangle(at, radius, tip)
    {
        let mut pb = SkiaPath::new();
        pb.move_to(tri[0][0] * scale, tri[0][1] * scale);
        pb.line_to(tri[1][0] * scale, tri[1][1] * scale);
        pb.line_to(tri[2][0] * scale, tri[2][1] * scale);
        pb.close();
        if let Some(path) = pb.finish() {
            pixmap.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
        }
    }

    let cx = at[0] * scale;
    let cy = at[1] * scale;
    let r = (radius * scale).max(6.0);
    if let Some(path) = SkiaPath::from_circle(cx, cy, r) {
        pixmap.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
    }
    let label = step_style.format_label(number);
    let label_size = (radius * 0.9 * scale).max(8.0);
    draw_label(pixmap, cx, cy, &label, label_size, WHITE, true);
}

/// Paints a compact vector icon of `step_style` inside `bounds` for toolbars.
pub(crate) fn paint_step_style_preview(
    window: &mut Window,
    cx: &mut App,
    bounds: Bounds<Pixels>,
    step_style: StepStyle,
    color: gpui_kit::Rgba,
) {
    let w = bounds.size.width.as_f32();
    let h = bounds.size.height.as_f32();
    let r = (h * 0.38).clamp(4.5, 6.2);
    let cx_f = if step_style.is_callout() { w * 0.42 } else { w * 0.5 };
    let cy_f = h * 0.5;
    if step_style.is_callout() {
        let tip = [w * 0.88, h * 0.82];
        if let Some(tri) = tail_triangle([cx_f, cy_f], r, tip) {
            let mut pb = PathBuilder::fill();
            pb.move_to(gpui_pt(bounds.origin, tri[0]));
            pb.line_to(gpui_pt(bounds.origin, tri[1]));
            pb.line_to(gpui_pt(bounds.origin, tri[2]));
            pb.close();
            if let Ok(path) = pb.build() {
                window.paint_path(path, color);
            }
        }
    }
    let center = gpui_pt(bounds.origin, [cx_f, cy_f]);
    let rp = px(r);
    window.paint_quad(
        fill(
            Bounds::new(point(center.x - rp, center.y - rp), size(rp * 2., rp * 2.)),
            color,
        )
        .corner_radii(rp),
    );
    let luma = 0.299 * color.r + 0.587 * color.g + 0.114 * color.b;
    let fg = if luma > 0.65 {
        rgb(0x111827)
    } else {
        rgb(0xFFFFFF)
    };
    let label = if step_style.is_letter() { "A" } else { "1" };
    let font_size = px((r * 1.45).clamp(7.5, 9.5));
    let run = TextRun {
        len: label.len(),
        font: font(".SystemUIFont").bold(),
        color: fg.into(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = window
        .text_system()
        .shape_line(SharedString::from(label), font_size, &[run], None);
    let lh = line.ascent + line.descent;
    let tx = center.x - line.width() / 2.;
    let ty = center.y - lh / 2.;
    let _ = line.paint(point(tx, ty), lh, TextAlign::Left, None, window, cx);
}
