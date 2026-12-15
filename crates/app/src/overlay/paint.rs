use gpui_kit::base::StyledExt as _;

use super::*;

impl OverlayView {
    /// Pixel loupe beside the cursor: the physical pixels under the pointer
    /// and the color of the center one.
    pub(super) fn render_magnifier(&self, viewport: Bounds<Pixels>, cx: &App) -> Option<AnyElement> {
        let at = self.pointer?;
        // The loupe is a pre-selection tool: once a region is locked it only
        // gets in the way of the toolbar, annotations and resize handles.
        if self.typing(cx) || self.selection_committed(cx) {
            return None;
        }
        let sample = self
            .session
            .read(cx)
            .frame(self.frame_ix)?
            .color_sample(at, MAGNIFIER_CELLS)?;
        let theme = cx.theme();
        let format = AppSettings::get(cx).capture.color_format;
        let compact_color = format.format_compact_rgb(sample.center);
        let side = MAGNIFIER_CELLS as usize;
        let grid = MAGNIFIER_CELLS as f32 * MAGNIFIER_CELL;
        let card_w = grid + MAGNIFIER_PAD * 2.0 + 2.0;
        let card_h = grid + MAGNIFIER_PAD * 2.0 + 58.0;
        let mut left = at.x.as_f32() + MAGNIFIER_GAP;
        if left + card_w > viewport.size.width.as_f32() {
            left = at.x.as_f32() - MAGNIFIER_GAP - card_w;
        }
        let mut top = at.y.as_f32() + MAGNIFIER_GAP;
        if top + card_h > viewport.size.height.as_f32() {
            top = at.y.as_f32() - MAGNIFIER_GAP - card_h;
        }
        let center = (side / 2) as f32 * MAGNIFIER_CELL;
        // 169 cells as 169 styled divs meant 169 layout nodes rebuilt on every
        // pointer move; one canvas paints the same quads with no layout at all.
        let cells = sample.cells.clone();
        let cell = MAGNIFIER_CELL;
        let grid_el = canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                for (ix, color) in cells.iter().enumerate() {
                    let at = point(
                        bounds.origin.x + px((ix % side) as f32 * cell),
                        bounds.origin.y + px((ix / side) as f32 * cell),
                    );
                    window.paint_quad(fill(Bounds::new(at, size(px(cell), px(cell))), rgb(*color)));
                }
            },
        )
        .w(px(grid))
        .h(px(grid));
        Some(
            div()
                .absolute()
                .left(px(left.max(0.0)))
                .top(px(top.max(0.0)))
                .w(px(card_w))
                .p(px(MAGNIFIER_PAD))
                .rounded(theme.radius)
                .border_1()
                .border_color(theme.border)
                .bg(theme.popover)
                .shadow_md()
                .overflow_hidden()
                .child(
                    div()
                        .relative()
                        .w(px(grid))
                        .h(px(grid))
                        .flex()
                        .flex_col()
                        .child(grid_el)
                        .child(
                            div()
                                .absolute()
                                .left(px(center - 1.0))
                                .top(px(center - 1.0))
                                .size(px(MAGNIFIER_CELL + 2.0))
                                .border_1()
                                .border_color(rgb(0x000000)),
                        )
                        .child(
                            div()
                                .absolute()
                                .left(px(center))
                                .top(px(center))
                                .size(px(MAGNIFIER_CELL))
                                .border_1()
                                .border_color(rgb(0xffffff)),
                        ),
                )
                .child(
                    div()
                        .pt(px(5.0))
                        .w(px(grid))
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(
                                    div()
                                        .size(px(12.0))
                                        .flex_none()
                                        .rounded(px(3.0))
                                        .bg(rgb(sample.center))
                                        .border_1()
                                        .border_color(theme.border),
                                )
                                .child(
                                    div()
                                        .text_size(px(10.0))
                                        .line_height(px(12.0))
                                        .font_medium()
                                        .whitespace_nowrap()
                                        .text_color(theme.muted_foreground)
                                        .child(format.label()),
                                ),
                        )
                        .child(
                            div()
                                .w_full()
                                .overflow_hidden()
                                .text_size(px(11.0))
                                .line_height(px(14.0))
                                .font_medium()
                                .whitespace_nowrap()
                                .text_color(theme.popover_foreground)
                                .child(compact_color),
                        )
                        .child(
                            div()
                                .w_full()
                                .overflow_hidden()
                                .text_size(px(10.0))
                                .line_height(px(13.0))
                                .whitespace_nowrap()
                                .text_color(theme.muted_foreground)
                                .child(t!("overlay.color_format_hint").to_string()),
                        ),
                )
                .into_any_element(),
        )
    }

    /// Copy the pixel under the cursor in the active color format (`C` before a selection).
    pub(super) fn copy_color(&mut self, cx: &mut Context<Self>) {
        if self.typing(cx) || self.selection_committed(cx) {
            return;
        }
        let session = self.session.read(cx);
        let Some(frame) = session.frame(self.frame_ix) else {
            return;
        };
        let display = frame.display_bounds().size;
        let position = self
            .pointer
            .or_else(|| {
                session
                    .committed_selection()
                    .filter(|selection| selection.frame_ix() == self.frame_ix)
                    .map(|selection| {
                        let bounds = selection.bounds();
                        point(
                            bounds.origin.x + bounds.size.width / 2.0,
                            bounds.origin.y + bounds.size.height / 2.0,
                        )
                    })
            })
            .unwrap_or_else(|| point(display.width / 2.0, display.height / 2.0));
        let Some(sample) = frame.color_sample(position, 1) else {
            return;
        };
        let formatted = AppSettings::get(cx)
            .capture
            .color_format
            .format_rgb(sample.center);
        cx.write_to_clipboard(ClipboardItem::new_string(formatted.clone()));
        self.show_toast(t!("overlay.color_copied", color = formatted).to_string(), cx);
    }

    /// Cycle through `HEX -> RGB -> HSL -> OKLCH` (`Tab`).
    pub(super) fn cycle_color_format(&mut self, cx: &mut Context<Self>) {
        if self.typing(cx) || self.ocr.is_active() {
            return;
        }
        let next = AppSettings::get(cx).capture.color_format.next();
        AppSettings::update(cx, |config| config.capture.color_format = next);
        if self.selection_committed(cx) {
            self.show_toast(
                t!("overlay.color_format_switched", format = next.label()).to_string(),
                cx,
            );
        }
        cx.notify();
    }

    pub(super) fn render_mask(
        &self,
        selections: &[Bounds<Pixels>],
        dim: bool,
        viewport: Bounds<Pixels>,
        cx: &App,
    ) -> Vec<gpui_kit::AnyElement> {
        if !dim {
            return Vec::new();
        }
        let color = mask_color(cx);
        shade_rects(selections, viewport)
            .into_iter()
            .map(|bounds| {
                div()
                    .absolute()
                    .left(bounds.origin.x)
                    .top(bounds.origin.y)
                    .w(bounds.size.width)
                    .h(bounds.size.height)
                    .bg(color)
                    .into_any_element()
            })
            .collect()
    }

    pub fn set_live_warning(&mut self, warning: bool, cx: &mut Context<Self>) {
        if self.live_warning != warning {
            self.live_warning = warning;
            cx.notify();
        }
    }

    pub fn set_recording_click_effect(
        &mut self,
        effect: Option<ClickEffect>,
        cx: &mut Context<Self>,
    ) {
        self.recording_click_effect = effect;
        self.recording_clicks.clear();
        cx.notify();
    }

    pub fn set_recording_clicks(&mut self, clicks: Vec<ActiveClick>, cx: &mut Context<Self>) {
        if clicks.is_empty() && self.recording_clicks.is_empty() {
            return;
        }
        self.recording_clicks = clicks;
        cx.notify();
    }
}

/// Dim-mask color from the configured opacity (0-100). A plain black with the
/// requested alpha keeps the outside uniformly dark regardless of theme;
/// higher opacity makes the un-dimmed selection stand out more.
pub(super) fn mask_color(cx: &App) -> Hsla {
    let alpha = (AppSettings::get(cx).capture.mask_opacity as f32 / 100.).clamp(0., 1.);
    gpui_kit::hsla(0., 0., 0., alpha)
}

/// A real, gaussian box-shadow. GPUI's drop-shadow shader fills the whole
/// shadow rect (including the element's interior) because it assumes an opaque
/// element covers the middle; our selection frame is transparent, so we paint
/// the shadow layer and then restore the pristine screenshot inside the frame
/// on top of it. Only the blur that bleeds outside the frame remains visible.
pub(super) fn selection_shadow(enabled: bool) -> Vec<BoxShadow> {
    if !enabled {
        return Vec::new();
    }
    vec![
        BoxShadow::new(px(0.), px(2.), gpui_kit::hsla(0., 0., 0., 0.5))
            .blur_radius(px(14.))
            .spread_radius(px(2.)),
    ]
}

/// A frame with a real gaussian shadow whose interior is restored to the
/// pristine screenshot. The shadow layer fills the whole rect; the image layer
/// clips the full-screen frame to the selection so only the blur bleeding past
/// the border is visible, never a dark tint over the pixels being captured.
pub(super) fn shadowed_frame(
    bounds: Bounds<Pixels>,
    shadows: Vec<BoxShadow>,
    image: &Arc<RenderImage>,
    viewport: Bounds<Pixels>,
    scale: f32,
    border: Hsla,
) -> Vec<AnyElement> {
    if shadows.is_empty() {
        return selection_outline(bounds, scale, border);
    }
    let mut layers = vec![
        div()
            .absolute()
            .left(bounds.origin.x)
            .top(bounds.origin.y)
            .w(bounds.size.width)
            .h(bounds.size.height)
            .shadow(shadows)
            .into_any_element(),
        div()
            .absolute()
            .left(bounds.origin.x)
            .top(bounds.origin.y)
            .w(bounds.size.width)
            .h(bounds.size.height)
            .overflow_hidden()
            .child(
                img(image.clone())
                    .absolute()
                    .left(-bounds.origin.x)
                    .top(-bounds.origin.y)
                    .w(viewport.size.width)
                    .h(viewport.size.height)
                    .object_fit(ObjectFit::Fill),
            )
            .into_any_element(),
    ];
    layers.extend(selection_outline(bounds, scale, border));
    layers
}

pub(super) fn selection_outline_rects(bounds: Bounds<Pixels>, scale: f32) -> [Bounds<Pixels>; 4] {
    let line = px(1.0 / scale);
    let left = bounds.origin.x;
    let top = bounds.origin.y;
    let right = bounds.right();
    let bottom = bounds.bottom();
    [
        Bounds::new(
            point(left - line, top - line),
            size(bounds.size.width + line + line, line),
        ),
        Bounds::new(
            point(left - line, bottom),
            size(bounds.size.width + line + line, line),
        ),
        Bounds::new(point(left - line, top), size(line, bounds.size.height)),
        Bounds::new(point(right, top), size(line, bounds.size.height)),
    ]
}

pub(super) fn selection_outline(bounds: Bounds<Pixels>, scale: f32, color: Hsla) -> Vec<AnyElement> {
    selection_outline_rects(bounds, scale)
        .into_iter()
        .map(|bounds| {
            div()
                .absolute()
                .left(bounds.origin.x)
                .top(bounds.origin.y)
                .w(bounds.size.width)
                .h(bounds.size.height)
                .bg(color)
                .into_any_element()
        })
        .collect()
}

/// A shaded band: top/bottom edges plus the free x-intervals inside it.
type ShadeBand = (f32, f32, Vec<(f32, f32)>);

/// The dimmed part of the viewport: everything outside the selected regions.
/// Splitting into horizontal bands with their free x-intervals keeps the four
/// strips of a single selection and still cuts several holes for Shift-drag.
pub(super) fn shade_rects(selections: &[Bounds<Pixels>], viewport: Bounds<Pixels>) -> Vec<Bounds<Pixels>> {
    const EPS: f32 = 0.01;
    let width = viewport.size.width.as_f32();
    let height = viewport.size.height.as_f32();
    if width <= 0.0 || height <= 0.0 {
        return Vec::new();
    }
    let rects: Vec<(f32, f32, f32, f32)> = selections
        .iter()
        .filter_map(|selection| {
            let left = selection.origin.x.as_f32().clamp(0.0, width);
            let top = selection.origin.y.as_f32().clamp(0.0, height);
            let right =
                (selection.origin.x.as_f32() + selection.size.width.as_f32()).clamp(0.0, width);
            let bottom =
                (selection.origin.y.as_f32() + selection.size.height.as_f32()).clamp(0.0, height);
            (right - left >= EPS && bottom - top >= EPS).then_some((left, top, right, bottom))
        })
        .collect();
    if rects.is_empty() {
        return vec![viewport];
    }
    let mut edges = vec![0.0, height];
    for (_, top, _, bottom) in &rects {
        edges.push(*top);
        edges.push(*bottom);
    }
    edges.sort_by(f32::total_cmp);
    edges.dedup_by(|a, b| (*a - *b).abs() < EPS);
    let mut bands: Vec<ShadeBand> = Vec::new();
    for pair in edges.windows(2) {
        let (top, bottom) = (pair[0], pair[1]);
        if bottom - top < EPS {
            continue;
        }
        let mut holes: Vec<(f32, f32)> = rects
            .iter()
            .filter(|(_, rect_top, _, rect_bottom)| {
                *rect_top <= top + EPS && bottom <= *rect_bottom + EPS
            })
            .map(|(left, _, right, _)| (*left, *right))
            .collect();
        holes.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut covered: Vec<(f32, f32)> = Vec::new();
        for (left, right) in holes {
            match covered.last_mut() {
                Some(last) if left <= last.1 + EPS => last.1 = last.1.max(right),
                _ => covered.push((left, right)),
            }
        }
        let mut free = Vec::new();
        let mut cursor = 0.0;
        for (left, right) in covered {
            if left - cursor > EPS {
                free.push((cursor, left));
            }
            cursor = cursor.max(right);
        }
        if width - cursor > EPS {
            free.push((cursor, width));
        }
        if free.is_empty() {
            continue;
        }
        // Only merge bands that actually touch. A hole spanning the full
        // viewport width leaves a band with no free space in between: merging
        // the strips above and below it would stretch one strip across the
        // hole and dim the selection it was supposed to leave clear.
        let same_as_last = bands.last().is_some_and(|(_, last_bottom, previous)| {
            (top - *last_bottom).abs() < EPS
                && previous.len() == free.len()
                && previous
                    .iter()
                    .zip(&free)
                    .all(|(a, b)| (a.0 - b.0).abs() < EPS && (a.1 - b.1).abs() < EPS)
        });
        if same_as_last {
            if let Some(last) = bands.last_mut() {
                last.1 = bottom;
            }
        } else {
            bands.push((top, bottom, free));
        }
    }
    bands
        .into_iter()
        .flat_map(|(top, bottom, free)| {
            free.into_iter().map(move |(left, right)| {
                Bounds::new(
                    viewport.origin + point(px(left), px(top)),
                    size(px(right - left), px(bottom - top)),
                )
            })
        })
        .collect()
}

/// The live recording frame: the capture overlay's look without the frozen
/// image — everything outside the region dimmed, and the one-pixel selection
/// border kept just outside the captured pixels so it stays out of the file.
pub(super) fn recording_frame(
    selection: Bounds<Pixels>,
    viewport: Bounds<Pixels>,
    scale: f32,
    warning: bool,
    click_effect: Option<ClickEffect>,
    clicks: &[ActiveClick],
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let outline = if warning {
        theme.warning
    } else {
        theme.primary
    };
    let live_clicks = click_effect
        .filter(|_| !clicks.is_empty())
        .map(|effect| (effect, clicks.to_vec()));
    div()
        .size_full()
        .children(
            shade_rects(&[selection], viewport)
                .into_iter()
                .map(|bounds| {
                    div()
                        .absolute()
                        .left(bounds.origin.x)
                        .top(bounds.origin.y)
                        .w(bounds.size.width)
                        .h(bounds.size.height)
                        .bg(mask_color(cx))
                        .into_any_element()
                }),
        )
        .children(selection_outline(selection, scale, outline))
        .when_some(live_clicks, |this, (effect, clicks)| {
            this.child(recording_click_layer(selection, effect, clicks))
        })
        .into_any_element()
}

/// Paints active click animations clipped to the recorded selection so the live
/// on-screen feedback matches what the recorder composites into the output.
fn recording_click_layer(
    selection: Bounds<Pixels>,
    effect: ClickEffect,
    clicks: Vec<ActiveClick>,
) -> AnyElement {
    const LIVE_CLICK_CANVAS: u32 = 96;
    let half = LIVE_CLICK_CANVAS as f32 / 2.0;
    div()
        .absolute()
        .left(selection.origin.x)
        .top(selection.origin.y)
        .w(selection.size.width)
        .h(selection.size.height)
        .overflow_hidden()
        .child(
            canvas(
                |_, _, _| (),
                move |bounds, _, window, _| {
                    for click in &clicks {
                        let center_x =
                            bounds.origin.x + px(click.x_ratio * bounds.size.width.as_f32());
                        let center_y =
                            bounds.origin.y + px(click.y_ratio * bounds.size.height.as_f32());
                        let origin_x = center_x - px(half);
                        let origin_y = center_y - px(half);
                        effect.visit_centered(
                            LIVE_CLICK_CANVAS,
                            click.progress,
                            1.0,
                            |x, y, color, opacity| {
                                let paint = Hsla {
                                    a: opacity as f32,
                                    ..Hsla::from(rgb((u32::from(color[0]) << 16)
                                        | (u32::from(color[1]) << 8)
                                        | u32::from(color[2])))
                                };
                                window.paint_quad(fill(
                                    Bounds::new(
                                        point(origin_x + px(x as f32), origin_y + px(y as f32)),
                                        size(px(1.15), px(1.15)),
                                    ),
                                    paint,
                                ));
                            },
                        );
                    }
                },
            )
            .size_full(),
        )
        .into_any_element()
}

pub(super) fn resize_cursor(handle: Option<ResizeHandle>) -> CursorStyle {
    match handle {
        None => CursorStyle::Crosshair,
        Some(ResizeHandle::NorthWest | ResizeHandle::SouthEast) => {
            CursorStyle::ResizeUpLeftDownRight
        }
        Some(ResizeHandle::NorthEast | ResizeHandle::SouthWest) => {
            CursorStyle::ResizeUpRightDownLeft
        }
        Some(ResizeHandle::North | ResizeHandle::South) => CursorStyle::ResizeUpDown,
        Some(ResizeHandle::East | ResizeHandle::West) => CursorStyle::ResizeLeftRight,
    }
}

/// Eight small squares on a committed selection, one per resize handle.
pub(super) fn resize_handles(bounds: Bounds<Pixels>, fill: Hsla, border: Hsla) -> Vec<AnyElement> {
    const SIZE: f32 = 8.0;
    let left = bounds.origin.x.as_f32();
    let top = bounds.origin.y.as_f32();
    let right = left + bounds.size.width.as_f32();
    let bottom = top + bounds.size.height.as_f32();
    let (mid_x, mid_y) = ((left + right) / 2.0, (top + bottom) / 2.0);
    [
        (left, top),
        (mid_x, top),
        (right, top),
        (right, mid_y),
        (right, bottom),
        (mid_x, bottom),
        (left, bottom),
        (left, mid_y),
    ]
    .into_iter()
    .map(|(x, y)| {
        div()
            .absolute()
            .left(px(x - SIZE / 2.0))
            .top(px(y - SIZE / 2.0))
            .size(px(SIZE))
            .rounded(px(2.0))
            .bg(fill)
            .border_1()
            .border_color(border)
            .into_any_element()
    })
    .collect()
}

/// 选区对齐到物理像素网格：半透明遮罩由四块矩形拼成，小数坐标的公共边会因抗锯齿显出横线。
pub(super) fn snap_bounds(bounds: Bounds<Pixels>, scale: f32) -> Bounds<Pixels> {
    let step = 1.0 / scale;
    let snap = |value: Pixels| px((value.as_f32() / step).round() * step);
    Bounds::new(
        point(snap(bounds.origin.x), snap(bounds.origin.y)),
        size(snap(bounds.size.width), snap(bounds.size.height)),
    )
}

