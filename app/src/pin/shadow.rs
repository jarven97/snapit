//! Self-drawn dual-layer Gaussian drop shadow and inset geometry for pinned
//! image windows.

use gpui_kit::{
    AnyElement, Bounds, BoxShadow, Corners, IntoElement as _, ParentElement as _, Pixels, Size,
    Styled as _, div, hsla, point, prelude::FluentBuilder as _, px, size,
};

pub(super) const SHADOW_INSET_TOP: f32 = 16.0;
pub(super) const SHADOW_INSET_RIGHT: f32 = 20.0;
pub(super) const SHADOW_INSET_BOTTOM: f32 = 24.0;
pub(super) const SHADOW_INSET_LEFT: f32 = 20.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct PinShadowInsets {
    pub(super) top: f32,
    pub(super) right: f32,
    pub(super) bottom: f32,
    pub(super) left: f32,
}

impl PinShadowInsets {
    pub(super) const ENABLED: Self = Self {
        top: SHADOW_INSET_TOP,
        right: SHADOW_INSET_RIGHT,
        bottom: SHADOW_INSET_BOTTOM,
        left: SHADOW_INSET_LEFT,
    };

    pub(super) const ZERO: Self = Self {
        top: 0.0,
        right: 0.0,
        bottom: 0.0,
        left: 0.0,
    };

    pub(super) fn for_enabled(enabled: bool) -> Self {
        if enabled { Self::ENABLED } else { Self::ZERO }
    }

    pub(super) fn is_enabled(self) -> bool {
        self.top > 0.0 || self.right > 0.0 || self.bottom > 0.0 || self.left > 0.0
    }

    pub(super) fn horizontal(self) -> f32 {
        self.left + self.right
    }

    pub(super) fn vertical(self) -> f32 {
        self.top + self.bottom
    }

    /// Expand a pin card size to include the outer transparent shadow padding.
    pub(super) fn expand_size(self, content: Size<Pixels>) -> Size<Pixels> {
        size(
            content.width + px(self.horizontal()),
            content.height + px(self.vertical()),
        )
    }

    /// Recover the inner pin card size from the padded window viewport size.
    pub(super) fn inset_size(self, window: Size<Pixels>) -> Size<Pixels> {
        size(
            (window.width - px(self.horizontal())).max(px(0.0)),
            (window.height - px(self.vertical())).max(px(0.0)),
        )
    }

    /// Expand a pin card bounds rectangle outward by the asymmetric shadow insets.
    pub(super) fn expand_bounds(self, content: Bounds<Pixels>) -> Bounds<Pixels> {
        Bounds::new(
            point(
                content.origin.x - px(self.left),
                content.origin.y - px(self.top),
            ),
            self.expand_size(content.size),
        )
    }

    /// Inset a padded pin window bounds rectangle back to the visible card bounds.
    pub(super) fn inset_bounds(self, window: Bounds<Pixels>) -> Bounds<Pixels> {
        Bounds::new(
            point(
                window.origin.x + px(self.left),
                window.origin.y + px(self.top),
            ),
            self.inset_size(window.size),
        )
    }

    /// Compute the visible card bounds inside a padded pin window's local coordinates.
    pub(super) fn card_bounds(self, viewport: Size<Pixels>) -> Bounds<Pixels> {
        Bounds::new(
            point(px(self.left), px(self.top)),
            self.inset_size(viewport),
        )
    }
}

/// Compute per-corner radii for a visible tile slice clipped against `clip_bounds`.
pub(super) fn tile_corner_radii(
    visible: Bounds<Pixels>,
    clip_bounds: Bounds<Pixels>,
    radius: Pixels,
) -> Corners<Pixels> {
    if radius <= px(0.0) {
        return Corners::default();
    }
    let at_top = (visible.top() - clip_bounds.top()).abs() <= px(0.5);
    let at_bottom = (visible.bottom() - clip_bounds.bottom()).abs() <= px(0.5);
    Corners {
        top_left: if at_top { radius } else { px(0.0) },
        top_right: if at_top { radius } else { px(0.0) },
        bottom_right: if at_bottom { radius } else { px(0.0) },
        bottom_left: if at_bottom { radius } else { px(0.0) },
    }
}

/// Dual-layer Gaussian box shadows matching floating panel elevation, scaled by `opacity`.
pub(super) fn pin_card_shadows(opacity: f32) -> Vec<BoxShadow> {
    let a = opacity.clamp(0.0, 1.0);
    vec![
        BoxShadow::new(px(0.0), px(4.0), hsla(0.0, 0.0, 0.0, 0.24 * a))
            .blur_radius(px(8.0))
            .spread_radius(px(-1.0)),
        BoxShadow::new(px(0.0), px(1.0), hsla(0.0, 0.0, 0.0, 0.16 * a))
            .blur_radius(px(2.5))
            .spread_radius(px(0.0)),
    ]
}

/// Disjoint clip rectangles outside `card` (four outer bands plus four corner
/// spandrel squares outside the rounded arcs) so GPUI's interior shadow fill
/// cannot darken translucent pins.
pub(super) fn translucent_shadow_regions(
    window_size: Size<Pixels>,
    card: Bounds<Pixels>,
    corner_radius: f32,
) -> Vec<Bounds<Pixels>> {
    let width = window_size.width;
    let height = window_size.height;
    let left = card.left();
    let top = card.top();
    let right = card.right();
    let bottom = card.bottom();
    let region = |x: Pixels, y: Pixels, w: Pixels, h: Pixels| Bounds::new(point(x, y), size(w, h));

    let mut regions = vec![
        region(px(0.0), px(0.0), width, top),
        region(px(0.0), bottom, width, height - bottom),
        region(px(0.0), top, left, bottom - top),
        region(right, top, width - right, bottom - top),
    ];

    let spandrel = px(
        (corner_radius.max(0.0) * (1.0 - std::f32::consts::FRAC_1_SQRT_2))
            .min(card.size.width.as_f32() * 0.5)
            .min(card.size.height.as_f32() * 0.5),
    );
    if spandrel > px(0.0) {
        regions.extend([
            region(left, top, spandrel, spandrel),
            region(right - spandrel, top, spandrel, spandrel),
            region(left, bottom - spandrel, spandrel, spandrel),
            region(right - spandrel, bottom - spandrel, spandrel, spandrel),
        ]);
    }

    regions
        .into_iter()
        .filter(|r| r.size.width > px(0.0) && r.size.height > px(0.0))
        .collect()
}

/// Render the pin card's drop shadow around `insets.card_bounds(viewport)`.
pub(super) fn render_pin_shadow(
    viewport: Size<Pixels>,
    insets: PinShadowInsets,
    corner_radius: f32,
    opacity: f32,
) -> AnyElement {
    if !insets.is_enabled() {
        return div().into_any_element();
    }
    let card = insets.card_bounds(viewport);
    if card.size.width <= px(0.0) || card.size.height <= px(0.0) {
        return div().into_any_element();
    }
    let shadows = pin_card_shadows(opacity);
    if opacity >= 0.999 {
        return div()
            .absolute()
            .left(card.origin.x)
            .top(card.origin.y)
            .w(card.size.width)
            .h(card.size.height)
            .when(corner_radius > 0.0, |this| this.rounded(px(corner_radius)))
            .shadow(shadows)
            .into_any_element();
    }

    div()
        .absolute()
        .inset_0()
        .children(
            translucent_shadow_regions(viewport, card, corner_radius)
                .into_iter()
                .map(|region| {
                    div()
                        .absolute()
                        .left(region.origin.x)
                        .top(region.origin.y)
                        .w(region.size.width)
                        .h(region.size.height)
                        .overflow_hidden()
                        .child(
                            div()
                                .absolute()
                                .left(card.origin.x - region.origin.x)
                                .top(card.origin.y - region.origin.y)
                                .w(card.size.width)
                                .h(card.size.height)
                                .when(corner_radius > 0.0, |this| {
                                    this.rounded(px(corner_radius))
                                })
                                .shadow(shadows.clone()),
                        )
                }),
        )
        .into_any_element()
}
