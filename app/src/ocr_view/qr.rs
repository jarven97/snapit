//! Hover-only in-place QR icon pill, link security confirmation dialog, and
//! RapidOCRLite failure recovery banner shared across OCR views.

use std::rc::Rc;

use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::component::{
    IconName, Sizable as _, Theme, WindowExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
};
use gpui_kit::{
    AnyElement, App, InteractiveElement as _, IntoElement as _, MouseButton, ParentElement as _,
    SharedString, Styled as _, Window, div, px,
};
use snapit_ocr::QrCode;

use crate::capture_toolbar;
use crate::ocr_models::RapidOcrRecovery;

use super::geometry::{ViewRect, block_to_viewport};

const PILL_HEIGHT: f32 = 32.0;
const PILL_WIDTH_SINGLE: f32 = 32.0;
const PILL_WIDTH_DOUBLE: f32 = 60.0;
const MAX_CONFIRM_URL_CHARS: usize = 360;

pub type QrActionFn = Rc<dyn Fn(String, &mut Window, &mut App)>;
pub type AfterOpenUrlFn = Rc<dyn Fn(&mut Window, &mut App)>;
pub type RecoveryActionFn = Rc<dyn Fn(RapidOcrRecovery, &mut Window, &mut App)>;

/// Compute the centered, clamped rect for the hover-only QR icon pill inside `container`.
pub fn qr_pill_rect(qr_rect: ViewRect, has_url: bool, container: ViewRect) -> ViewRect {
    let pill_w = if has_url {
        PILL_WIDTH_DOUBLE
    } else {
        PILL_WIDTH_SINGLE
    };
    let pill_h = PILL_HEIGHT;
    let cx = qr_rect.x + qr_rect.w * 0.5;
    let cy = qr_rect.y + qr_rect.h * 0.5;
    let max_x = (container.right() - pill_w).max(container.x);
    let max_y = (container.bottom() - pill_h).max(container.y);
    ViewRect {
        x: (cx - pill_w * 0.5).clamp(container.x, max_x),
        y: (cy - pill_h * 0.5).clamp(container.y, max_y),
        w: pill_w,
        h: pill_h,
    }
}

/// Hit-test decoded QR codes at `(local_x, local_y)` in viewport coordinates.
/// Preserves `active` while the pointer stays over either the QR code or its
/// centered pill so moving onto a pill wider than a small QR code never flickers.
pub fn hit_test_qr(
    local_x: f32,
    local_y: f32,
    qr_codes: &[QrCode],
    img_w: u32,
    img_h: u32,
    target: ViewRect,
    active: Option<usize>,
) -> Option<usize> {
    if qr_codes.is_empty() || img_w == 0 || img_h == 0 || target.w <= 0.0 || target.h <= 0.0 {
        return None;
    }
    if let Some(ix) = active
        && let Some(qr) = qr_codes.get(ix)
    {
        let r = block_to_viewport(qr.bounds, img_w, img_h, target);
        let pill = qr_pill_rect(r, qr.http_url().is_some(), target);
        if r.contains(local_x, local_y) || pill.contains(local_x, local_y) {
            return Some(ix);
        }
    }
    qr_codes.iter().enumerate().find_map(|(ix, qr)| {
        let r = block_to_viewport(qr.bounds, img_w, img_h, target);
        r.contains(local_x, local_y).then_some(ix)
    })
}

/// Render the hover-only icon pill centered over the hovered QR code inside `target`.
#[allow(clippy::too_many_arguments)]
pub fn render_qr_hover_pill(
    qr: &QrCode,
    qr_ix: usize,
    img_w: u32,
    img_h: u32,
    target: ViewRect,
    id_prefix: &str,
    on_copy: QrActionFn,
    on_open_url: QrActionFn,
    theme: &Theme,
) -> AnyElement {
    let r = block_to_viewport(qr.bounds, img_w, img_h, target);
    let safe_url = qr.http_url().map(str::to_string);
    let pill = qr_pill_rect(r, safe_url.is_some(), target);
    let payload = qr.payload.clone();
    let copy_id = SharedString::from(format!("{id_prefix}-copy-{qr_ix}"));
    let open_id = SharedString::from(format!("{id_prefix}-link-{qr_ix}"));
    let pill_id = SharedString::from(format!("{id_prefix}-pill-{qr_ix}"));

    let mut row = h_flex().items_center().gap_1().child(
        Button::new(copy_id)
            .small()
            .compact()
            .ghost()
            .icon(IconName::Copy)
            .tooltip(t!("qr.copy").to_string())
            .accessibility_label(t!("qr.copy").to_string())
            .on_click(move |_, window, cx| {
                on_copy(payload.clone(), window, cx);
            }),
    );

    if let Some(url) = safe_url {
        row = row.child(
            Button::new(open_id)
                .small()
                .compact()
                .ghost()
                .icon(LucideIcon::Link)
                .tooltip(t!("qr.open_link").to_string())
                .accessibility_label(t!("qr.open_link").to_string())
                .on_click(move |_, window, cx| {
                    on_open_url(url.clone(), window, cx);
                }),
        );
    }

    capture_toolbar::toolbar_card(theme)
        .id(pill_id)
        .absolute()
        .left(px(pill.x))
        .top(px(pill.y))
        .p_1()
        .occlude()
        .cursor_default()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
        .child(row)
        .into_any_element()
}

/// Ask the user to confirm before opening a QR-decoded external `http(s)` URL.
pub fn confirm_open_qr_url(
    url: String,
    after_open: Option<AfterOpenUrlFn>,
    window: &mut Window,
    cx: &mut App,
) {
    let display_url = if url.chars().count() > MAX_CONFIRM_URL_CHARS {
        let mut short: String = url.chars().take(MAX_CONFIRM_URL_CHARS - 1).collect();
        short.push('…');
        short
    } else {
        url.clone()
    };

    window.open_alert_dialog(cx, move |dialog, _, _| {
        let url = url.clone();
        let after_open = after_open.clone();
        dialog
            .title(t!("qr.open_confirm.title").to_string())
            .description(t!("qr.open_confirm.desc", url = display_url.clone()).to_string())
            .confirm()
            .ok_text(t!("qr.open_confirm.ok").to_string())
            .cancel_text(t!("qr.open_confirm.cancel").to_string())
            .on_ok(move |_, window, cx| {
                cx.open_url(&url);
                if let Some(after) = after_open.as_ref() {
                    after(window, cx);
                }
                true
            })
    });
}

/// Render an inline RapidOCRLite recovery banner for the standalone `OcrView`.
pub fn render_recovery_banner(
    recovery: RapidOcrRecovery,
    on_action: RecoveryActionFn,
    theme: &Theme,
) -> AnyElement {
    h_flex()
        .items_center()
        .justify_between()
        .gap_2()
        .rounded_md()
        .border_1()
        .border_color(theme.border)
        .bg(theme.secondary)
        .px_3()
        .py_2()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_xs()
                .text_color(theme.foreground)
                .child(recovery.hint_text()),
        )
        .child(
            Button::new("ocr-view-recovery")
                .small()
                .outline()
                .label(recovery.action_label())
                .on_click(move |_, window, cx| {
                    on_action(recovery, window, cx);
                }),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use snapit_ocr::TextBounds;

    #[test]
    fn qr_pill_rect_centers_and_clamps_inside_container() {
        let container = ViewRect {
            x: 10.0,
            y: 20.0,
            w: 200.0,
            h: 200.0,
        };
        let centered_qr = ViewRect {
            x: 70.0,
            y: 80.0,
            w: 80.0,
            h: 80.0,
        };
        assert_eq!(
            qr_pill_rect(centered_qr, true, container),
            ViewRect {
                x: 80.0,
                y: 104.0,
                w: 60.0,
                h: 32.0,
            }
        );

        let edge_qr = ViewRect {
            x: 10.0,
            y: 20.0,
            w: 16.0,
            h: 16.0,
        };
        assert_eq!(
            qr_pill_rect(edge_qr, true, container),
            ViewRect {
                x: 10.0,
                y: 20.0,
                w: 60.0,
                h: 32.0,
            }
        );
    }

    #[test]
    fn hit_test_qr_tracks_qr_rect_and_keeps_active_pill_hovered() {
        let target = ViewRect {
            x: 0.0,
            y: 0.0,
            w: 200.0,
            h: 200.0,
        };
        let qrs = vec![QrCode::new(
            "https://example.com",
            TextBounds::new(90.0, 90.0, 20.0, 20.0),
        )];
        // Centered pill spans x=70..130, y=84..116, wider than the 20x20 QR rect.
        assert_eq!(hit_test_qr(75.0, 100.0, &qrs, 200, 200, target, None), None);
        assert_eq!(hit_test_qr(100.0, 100.0, &qrs, 200, 200, target, None), Some(0));
        // Once active, moving onto the pill edge stays hovered.
        assert_eq!(hit_test_qr(75.0, 100.0, &qrs, 200, 200, target, Some(0)), Some(0));
        // Moving outside both QR and pill clears hover.
        assert_eq!(hit_test_qr(10.0, 10.0, &qrs, 200, 200, target, Some(0)), None);
    }
}
