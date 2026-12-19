use super::{
    STYLE_ROW_GAP, STYLE_ROW_HEIGHT, STYLE_ROW_WIDTH, TOOLBAR_GAP, TOOLBAR_HEIGHT,
    TOOLBAR_WIDTH, clamp_toolbar_origin, selection_outline_rects, shade_rects,
    style_row_origin, style_row_size_from_measurement, toolbar_origin,
};
use gpui_kit::{Bounds, Pixels, point, px, size};

fn bounds(x: f32, y: f32, width: f32, height: f32) -> Bounds<Pixels> {
    Bounds::new(point(px(x), px(y)), size(px(width), px(height)))
}

fn covered(rects: &[Bounds<Pixels>], x: f32, y: f32) -> bool {
    rects.iter().any(|rect| {
        let left = rect.origin.x.as_f32();
        let top = rect.origin.y.as_f32();
        x >= left
            && x < left + rect.size.width.as_f32()
            && y >= top
            && y < top + rect.size.height.as_f32()
    })
}

#[test]
fn selection_outline_stays_one_device_pixel_outside_the_selection() {
    let selection = bounds(10.5, 20.5, 100.5, 50.5);
    let [top, bottom, left, right] = selection_outline_rects(selection, 2.0);
    assert_eq!(top, bounds(10., 20., 101.5, 0.5));
    assert_eq!(bottom, bounds(10., 71., 101.5, 0.5));
    assert_eq!(left, bounds(10., 20.5, 0.5, 50.5));
    assert_eq!(right, bounds(111., 20.5, 0.5, 50.5));
}

#[test]
fn shade_leaves_every_selection_uncovered() {
    let viewport = bounds(0., 0., 100., 100.);
    let selections = [bounds(10., 10., 20., 20.), bounds(50., 50., 30., 40.)];
    let shade = shade_rects(&selections, viewport);
    assert!(!covered(&shade, 20., 20.));
    assert!(!covered(&shade, 60., 60.));
    assert!(covered(&shade, 5., 5.));
    assert!(covered(&shade, 40., 40.));
    assert!(covered(&shade, 90., 20.));
    let area: f32 = shade
        .iter()
        .map(|rect| rect.size.width.as_f32() * rect.size.height.as_f32())
        .sum();
    assert!((area - (100.0 * 100.0 - 20.0 * 20.0 - 30.0 * 40.0)).abs() < 0.1);
}

#[test]
fn shade_covers_everything_without_selections() {
    let viewport = bounds(0., 0., 100., 100.);
    let shade = shade_rects(&[], viewport);
    assert_eq!(shade.len(), 1);
    assert_eq!(shade[0], viewport);
}

#[test]
fn shade_keeps_a_full_width_selection_clear() {
    // A window as wide as the display leaves two strips with identical
    // free intervals and an empty band between them. Merging those strips
    // would dim the very window the user snapped to.
    let viewport = bounds(0., 0., 1728., 1117.);
    let selection = bounds(0., 115., 1728., 757.);
    let shade = shade_rects(&[selection], viewport);
    assert_eq!(shade.len(), 2);
    assert_eq!(shade[0], bounds(0., 0., 1728., 115.));
    assert_eq!(shade[1], bounds(0., 872., 1728., 245.));
    assert!(!covered(&shade, 100., 200.));
    assert!(!covered(&shade, 100., 800.));
    assert!(covered(&shade, 100., 50.));
    assert!(covered(&shade, 100., 1000.));
}

#[test]
fn shade_keeps_several_full_width_selections_clear() {
    let viewport = bounds(0., 0., 100., 100.);
    let selections = [bounds(0., 10., 100., 20.), bounds(0., 50., 100., 20.)];
    let shade = shade_rects(&selections, viewport);
    assert_eq!(shade.len(), 3);
    let area: f32 = shade
        .iter()
        .map(|rect| rect.size.width.as_f32() * rect.size.height.as_f32())
        .sum();
    assert!((area - 6000.0).abs() < 0.1);
    assert!(!covered(&shade, 50., 20.));
    assert!(!covered(&shade, 50., 60.));
    assert!(covered(&shade, 50., 40.));
    assert!(covered(&shade, 50., 90.));
}

#[test]
fn shade_is_empty_for_a_full_viewport_selection() {
    let viewport = bounds(0., 0., 100., 100.);
    assert!(shade_rects(&[viewport], viewport).is_empty());
}

#[test]
fn toolbar_origin_places_below_selection_when_room_allows() {
    let viewport = bounds(0., 0., 1200., 800.);
    let selection = bounds(200., 100., 600., 300.);
    assert_eq!(
        toolbar_origin(selection, viewport, TOOLBAR_HEIGHT),
        point(px(800. - TOOLBAR_WIDTH), px(400. + TOOLBAR_GAP))
    );
}

#[test]
fn style_row_uses_the_primary_toolbar_height() {
    assert_eq!(STYLE_ROW_HEIGHT, TOOLBAR_HEIGHT);
}

#[test]
fn style_row_position_ignores_inner_measurement_height() {
    let viewport = size(px(1200.), px(800.));
    let toolbar_origin = point(px(300.), px(748.));
    let toolbar_size = size(px(TOOLBAR_WIDTH), px(TOOLBAR_HEIGHT));
    let initial = style_row_size_from_measurement(None);
    let measured = style_row_size_from_measurement(Some(bounds(
        0.,
        0.,
        STYLE_ROW_WIDTH - 2.,
        STYLE_ROW_HEIGHT - 2.,
    )));

    assert_eq!(measured.height, initial.height);
    assert_eq!(
        style_row_origin(toolbar_origin, viewport, toolbar_size, initial),
        style_row_origin(toolbar_origin, viewport, toolbar_size, measured)
    );
}

#[test]
fn style_row_opens_below_without_moving_the_toolbar() {
    let viewport = size(px(1200.), px(800.));
    let toolbar_origin = point(px(300.), px(400.));
    let toolbar_size = size(px(TOOLBAR_WIDTH), px(TOOLBAR_HEIGHT));
    let style_size = size(px(STYLE_ROW_WIDTH), px(STYLE_ROW_HEIGHT));
    assert_eq!(
        style_row_origin(toolbar_origin, viewport, toolbar_size, style_size),
        point(
            toolbar_origin.x,
            toolbar_origin.y + toolbar_size.height + px(STYLE_ROW_GAP)
        )
    );
}

#[test]
fn style_row_flips_above_when_the_bottom_is_blocked() {
    let viewport = bounds(0., 0., 1200., 800.);
    let selection = bounds(200., 440., 600., 300.);
    let toolbar_origin = toolbar_origin(selection, viewport, TOOLBAR_HEIGHT);
    let toolbar_size = size(px(TOOLBAR_WIDTH), px(TOOLBAR_HEIGHT));
    let style_size = size(px(STYLE_ROW_WIDTH), px(STYLE_ROW_HEIGHT));
    assert_eq!(toolbar_origin.y, px(740. + TOOLBAR_GAP));
    assert_eq!(
        style_row_origin(toolbar_origin, viewport.size, toolbar_size, style_size),
        point(
            toolbar_origin.x,
            toolbar_origin.y - style_size.height - px(STYLE_ROW_GAP)
        )
    );
}

#[test]
fn style_row_clamps_independently_at_viewport_edges() {
    let viewport = size(px(800.), px(600.));
    let toolbar_size = size(px(TOOLBAR_WIDTH), px(TOOLBAR_HEIGHT));
    let style_size = size(px(STYLE_ROW_WIDTH), px(STYLE_ROW_HEIGHT));
    let clamped = style_row_origin(
        point(px(700.), px(590.)),
        viewport,
        toolbar_size,
        style_size,
    );
    assert_eq!(clamped.x, px(800. - STYLE_ROW_WIDTH));
    assert_eq!(clamped.y, px(550.));

    let negative = style_row_origin(
        point(px(-20.), px(-10.)),
        viewport,
        toolbar_size,
        style_size,
    );
    assert_eq!(negative, point(px(0.), px(30.)));

    let cramped = style_row_origin(
        point(px(-20.), px(-10.)),
        size(px(200.), px(60.)),
        toolbar_size,
        style_size,
    );
    assert_eq!(cramped, point(px(0.), px(24.)));
}

#[test]
fn clamp_toolbar_origin_uses_only_the_primary_toolbar_height() {
    let viewport = size(px(800.), px(600.));
    let clamped = clamp_toolbar_origin(point(px(700.), px(590.)), viewport, TOOLBAR_HEIGHT);
    assert_eq!(clamped.x, px(800. - TOOLBAR_WIDTH));
    assert_eq!(clamped.y, px(600. - TOOLBAR_HEIGHT));
}

#[cfg(target_os = "macos")]
#[test]
fn macos_window_levels_stay_above_menu_bar_and_below_popup_menu() {
    use super::{
        FLOATING_WINDOW_LEVEL, OVERLAY_WINDOW_LEVEL, RECORDING_OUTLINE_WINDOW_LEVEL,
    };

    const {
        assert!(24 < RECORDING_OUTLINE_WINDOW_LEVEL);
        assert!(RECORDING_OUTLINE_WINDOW_LEVEL < FLOATING_WINDOW_LEVEL);
        assert!(FLOATING_WINDOW_LEVEL < OVERLAY_WINDOW_LEVEL);
        assert!(OVERLAY_WINDOW_LEVEL < 101);
    }
}

#[cfg(target_os = "macos")]
#[test]
fn macos_gpui_view_exposes_window_level_for_ime() {
    super::macos_window::install();
    let view_class = objc2::runtime::AnyClass::get(c"GPUIView")
        .expect("GPUIView class should be registered by gpui-pre-macos");
    assert!(
        view_class.instance_method(objc2::sel!(windowLevel)).is_some(),
        "GPUIView must implement NSTextInputClient windowLevel"
    );
}
