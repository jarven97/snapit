//! Shared floating Pin Card model and desktop-parity borderless GPUI renderer for `snapit-ui`.

use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::component::{ActiveTheme as _, scroll::ScrollableElement as _};
use gpui_kit::{
    App, Bounds, ImageSource, InteractiveElement as _, IntoElement, MouseButton, MouseDownEvent,
    ObjectFit, ParentElement as _, Pixels, Point, RenderImage, ScrollEvent, ScrollHandle, Size,
    StatefulInteractiveElement as _, Styled as _, StyledImage as _, Window, div, hsla, img, point,
    px, size,
};
use snapit_core::RgbaImage;

pub const PIN_ZOOM_RANGE: (f32, f32) = (0.1, 5.0);
pub const PIN_MIN_OPACITY: f32 = 0.2;
pub const PIN_MAX_INITIAL_SHARE: f32 = 0.6;
pub const PIN_MIN_SIDE: f32 = 24.0;
pub const PIN_CORNER_RADIUS: f32 = 8.0;

/// A floating borderless pinned screenshot card rendered above host desktop windows,
/// mirroring SnapIt desktop's `PinView` sizing, drag, zoom, opacity, and right-click model.
#[derive(Clone)]
pub struct PinnedCard {
    pub id: u64,
    pub title: String,
    pub rgba: Arc<RgbaImage>,
    pub render_image: Arc<RenderImage>,
    pub origin: Point<Pixels>,
    pub size: Size<Pixels>,
    pub natural_size: Size<Pixels>,
    pub scale: f32,
    pub zoom: f32,
    pub opacity: f32,
    pub scrollable: bool,
    pub scroll_handle: ScrollHandle,
    pub width_px: u32,
    pub height_px: u32,
}

impl PinnedCard {
    pub fn set_zoom(&mut self, zoom: f32, viewport: Size<Pixels>) {
        let zoom = zoom.clamp(PIN_ZOOM_RANGE.0, PIN_ZOOM_RANGE.1);
        self.zoom = zoom;
        let mut next = size(
            (self.natural_size.width * zoom).max(px(PIN_MIN_SIDE)),
            (self.natural_size.height * zoom).max(px(PIN_MIN_SIDE)),
        );
        if self.scrollable {
            let max_h = (viewport.height * 0.85).max(px(PIN_MIN_SIDE));
            next.height = next.height.min(max_h).max(px(PIN_MIN_SIDE));
        }
        self.size = next;
    }

    pub fn set_opacity(&mut self, opacity: f32) {
        self.opacity = opacity.clamp(PIN_MIN_OPACITY, 1.0);
    }
}

/// Active drag state for a floating Pin Card.
#[derive(Clone, Copy, Debug)]
pub struct PinCardDrag {
    pub card_id: u64,
    pub grab_offset: Point<Pixels>,
}

pub type PinDragCallback = Rc<dyn Fn(u64, &MouseDownEvent, &mut Window, &mut App)>;
pub type PinCloseCallback = Rc<dyn Fn(u64, &mut Window, &mut App)>;
pub type PinContextMenuCallback = Rc<dyn Fn(u64, Point<Pixels>, &mut Window, &mut App)>;
pub type PinFloatCallback = Rc<dyn Fn(u64, f32, &mut Window, &mut App)>;

/// Interactive callbacks wired into [`render_pin_card`].
pub struct PinCardCallbacks {
    pub on_start_drag: PinDragCallback,
    pub on_close: PinCloseCallback,
    pub on_context_menu: PinContextMenuCallback,
    pub on_zoom: PinFloatCallback,
    pub on_opacity: PinFloatCallback,
}

/// Builds a [`PinnedCard`] with desktop-parity 1:1 logical sizing.
///
/// - When `placement` is `Some(bounds)` (pinned directly from a capture selection):
///   normal captures open at exact selection size (`zoom = 1.0`, no shrinking);
///   tall/scroll captures keep exact width and scroll vertically within 75% viewport height.
/// - When `placement` is `None` (pinned from History or Pin Last Capture):
///   fits within 60% of the viewport (capped at 1:1, never upscaled) and centers.
pub fn build_pinned_card(
    id: u64,
    rgba: RgbaImage,
    placement: Option<Bounds<Pixels>>,
    scale: f32,
    viewport: Size<Pixels>,
    top_inset: f32,
) -> PinnedCard {
    let (width_px, height_px) = rgba.dimensions();
    let safe_scale = scale.max(0.5);
    let render_image = snapit_annotate::rgba_to_render_image(&rgba);
    let natural_size = size(
        px((width_px.max(1) as f32 / safe_scale).max(PIN_MIN_SIDE)),
        px((height_px.max(1) as f32 / safe_scale).max(PIN_MIN_SIDE)),
    );
    let is_tall = natural_size.height > viewport.height * 0.8
        && natural_size.height > natural_size.width * 1.5;

    let (origin, card_size, zoom, scrollable) = match placement {
        Some(bounds) => {
            if is_tall {
                let win_w = bounds.size.width.max(px(PIN_MIN_SIDE));
                let win_h = bounds
                    .size
                    .height
                    .min(viewport.height * 0.75)
                    .max(px(PIN_MIN_SIDE));
                let ox = bounds
                    .origin
                    .x
                    .as_f32()
                    .clamp(0.0, (viewport.width.as_f32() - win_w.as_f32()).max(0.0));
                let oy = bounds.origin.y.as_f32().clamp(
                    top_inset,
                    (viewport.height.as_f32() - win_h.as_f32()).max(top_inset),
                );
                (point(px(ox), px(oy)), size(win_w, win_h), 1.0, true)
            } else {
                let win_w = bounds.size.width.max(px(PIN_MIN_SIDE));
                let win_h = bounds.size.height.max(px(PIN_MIN_SIDE));
                let ox = bounds
                    .origin
                    .x
                    .as_f32()
                    .clamp(0.0, (viewport.width.as_f32() - win_w.as_f32()).max(0.0));
                let oy = bounds.origin.y.as_f32().clamp(
                    top_inset,
                    (viewport.height.as_f32() - win_h.as_f32()).max(top_inset),
                );
                (point(px(ox), px(oy)), size(win_w, win_h), 1.0, false)
            }
        }
        None => {
            if is_tall {
                let zoom = ((viewport.width * 0.55) / natural_size.width).clamp(0.25, 1.0);
                let win_w = (natural_size.width * zoom).max(px(PIN_MIN_SIDE));
                let win_h = (natural_size.height * zoom)
                    .min(viewport.height * 0.75)
                    .max(px(PIN_MIN_SIDE));
                let ox = ((viewport.width.as_f32() - win_w.as_f32()) * 0.5).max(0.0);
                let oy = (top_inset
                    + ((viewport.height.as_f32() - top_inset - win_h.as_f32()) * 0.5).max(12.0))
                .max(top_inset);
                (point(px(ox), px(oy)), size(win_w, win_h), zoom, true)
            } else {
                let zoom = ((viewport.width / natural_size.width)
                    .min(viewport.height / natural_size.height)
                    * PIN_MAX_INITIAL_SHARE)
                    .min(1.0);
                let win_w = (natural_size.width * zoom).max(px(PIN_MIN_SIDE));
                let win_h = (natural_size.height * zoom).max(px(PIN_MIN_SIDE));
                let ox = ((viewport.width.as_f32() - win_w.as_f32()) * 0.5).max(0.0);
                let oy = (top_inset
                    + ((viewport.height.as_f32() - top_inset - win_h.as_f32()) * 0.5).max(12.0))
                .max(top_inset);
                (point(px(ox), px(oy)), size(win_w, win_h), zoom, false)
            }
        }
    };

    PinnedCard {
        id,
        title: format!("Pin #{id} ({width_px}×{height_px})"),
        rgba: Arc::new(rgba),
        render_image,
        origin,
        size: card_size,
        natural_size,
        scale: safe_scale,
        zoom,
        opacity: 1.0,
        scrollable,
        scroll_handle: ScrollHandle::new(),
        width_px,
        height_px,
    }
}

/// Renders a borderless floating Pin Card matching SnapIt desktop's `PinView`:
/// - Frameless image with subtle rounded corners and drop shadow
/// - Drag from anywhere on the image; double-click to close
/// - Right-click opens the host context menu
/// - Mouse wheel zooms (or scrolls vertically for tall pins; Cmd/Ctrl+wheel zooms; Alt+wheel changes opacity)
pub fn render_pin_card(
    card: &PinnedCard,
    callbacks: PinCardCallbacks,
    cx: &App,
) -> gpui_kit::AnyElement {
    let id = card.id;
    let origin = card.origin;
    let theme = cx.theme();
    let zoom = card.zoom;
    let opacity = card.opacity;
    let scrollable = card.scrollable;
    let on_start_drag = callbacks.on_start_drag;
    let on_close = callbacks.on_close;
    let on_context_menu = callbacks.on_context_menu;
    let on_zoom = callbacks.on_zoom;
    let on_opacity = callbacks.on_opacity;

    let content_w = (card.natural_size.width * zoom).max(px(PIN_MIN_SIDE));
    let content_h = (card.natural_size.height * zoom).max(px(PIN_MIN_SIDE));

    div()
        .id(("snapit-pin-card", id))
        .occlude()
        .absolute()
        .left(origin.x)
        .top(origin.y)
        .w(card.size.width)
        .h(card.size.height)
        .rounded(px(PIN_CORNER_RADIUS))
        .overflow_hidden()
        .border_1()
        .border_color(hsla(0.0, 0.0, 0.5, 0.24))
        .bg(theme.background)
        .opacity(opacity)
        .shadow_lg()
        .cursor_move()
        .on_mouse_down(MouseButton::Left, move |event, window, cx| {
            if event.click_count >= 2 {
                on_close(id, window, cx);
            } else {
                on_start_drag(id, event, window, cx);
            }
            cx.stop_propagation();
        })
        .on_mouse_down(MouseButton::Right, move |event, window, cx| {
            on_context_menu(id, event.position, window, cx);
            cx.stop_propagation();
        })
        .on_scroll(move |event: &ScrollEvent, window, cx| {
            let delta = event.delta.pixel_delta(window.line_height()).y.as_f32();
            if delta == 0.0 {
                return;
            }
            if event.modifiers.alt {
                on_opacity(id, opacity + delta * 0.002, window, cx);
                cx.stop_propagation();
            } else if !scrollable || event.modifiers.platform || event.modifiers.control {
                on_zoom(id, zoom * (delta * 0.005).exp(), window, cx);
                cx.stop_propagation();
            }
        })
        .child(if scrollable {
            div()
                .id(("snapit-pin-scroll-wrap", id))
                .size_full()
                .relative()
                .child(
                    div()
                        .id(("snapit-pin-scroll", id))
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&card.scroll_handle)
                        .child(
                            div().w(content_w).h(content_h).child(
                                img(ImageSource::Render(Arc::clone(&card.render_image)))
                                    .size_full()
                                    .object_fit(ObjectFit::Fill),
                            ),
                        ),
                )
                .vertical_scrollbar(&card.scroll_handle)
                .into_any_element()
        } else {
            img(ImageSource::Render(Arc::clone(&card.render_image)))
                .size_full()
                .object_fit(ObjectFit::Fill)
                .into_any_element()
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_pinned_card_preserves_exact_selection_size_without_shrinking() {
        let viewport = size(px(1440.0), px(900.0));
        // 1600×1000 physical pixels at scale 2.0 == 800×500 logical selection.
        let rgba = RgbaImage::new(1600, 1000);
        let selection = Bounds::new(point(px(120.0), px(80.0)), size(px(800.0), px(500.0)));
        let card = build_pinned_card(1, rgba, Some(selection), 2.0, viewport, 26.0);

        assert_eq!(card.size, size(px(800.0), px(500.0)));
        assert_eq!(card.natural_size, size(px(800.0), px(500.0)));
        assert_eq!(card.origin, point(px(120.0), px(80.0)));
        assert_eq!(card.zoom, 1.0);
        assert_eq!(card.opacity, 1.0);
        assert!(!card.scrollable);
    }

    #[test]
    fn build_pinned_card_scrolls_tall_captures_at_full_width() {
        let viewport = size(px(1440.0), px(900.0));
        // 500×2400 logical tall scroll screenshot (scale 1.0).
        let rgba = RgbaImage::new(500, 2400);
        let selection = Bounds::new(point(px(200.0), px(60.0)), size(px(500.0), px(500.0)));
        let card = build_pinned_card(2, rgba, Some(selection), 1.0, viewport, 26.0);

        assert!(card.scrollable);
        assert_eq!(card.size.width, px(500.0));
        assert_eq!(card.size.height, px(500.0));
        assert_eq!(card.natural_size, size(px(500.0), px(2400.0)));
    }

    #[test]
    fn build_pinned_card_centers_and_fits_when_opened_from_history() {
        let viewport = size(px(1200.0), px(800.0));
        let rgba = RgbaImage::new(1000, 600);
        let mut card = build_pinned_card(3, rgba, None, 1.0, viewport, 26.0);

        // 60% of 1200 = 720, 60% of 800 = 480 -> zoom = min(1200/1000, 800/600) * 0.6 = 0.72.
        assert!((card.zoom - 0.72).abs() < 0.01);
        assert!((card.size.width.as_f32() - 720.0).abs() < 1.0);
        assert!((card.size.height.as_f32() - 432.0).abs() < 1.0);

        card.set_zoom(1.0, viewport);
        assert_eq!(card.size, size(px(1000.0), px(600.0)));

        card.set_opacity(0.05);
        assert_eq!(card.opacity, PIN_MIN_OPACITY);
        card.set_opacity(1.5);
        assert_eq!(card.opacity, 1.0);
    }
}
