use std::sync::Arc;
use snapit_capture::RgbaImage;
use crate::session;

use super::*;

#[test]
fn preview_range_uses_the_same_width_scale_on_both_axes() {
    assert_eq!(preview_tile_range(0.0, 100.0, 0.5, 2280), (0, 600));
    assert_eq!(preview_tile_range(100.0, 100.0, 0.5, 500), (100, 400));
}

#[test]
fn scaled_downward_growth_preserves_and_follows_the_bottom() {
    assert_eq!(
        anchored_preview_offset(100.0, 1000, 1200, 0, ScrollDirection::Down, 200.0, 0.5),
        100.0
    );
    assert_eq!(
        anchored_preview_offset(300.0, 1000, 1200, 0, ScrollDirection::Down, 200.0, 0.5),
        400.0
    );
}

#[test]
fn first_preview_frame_starts_at_the_top() {
    assert_eq!(
        anchored_preview_offset(0.0, 0, 2280, 0, ScrollDirection::Down, 1140.0, 0.5),
        0.0
    );
    assert_eq!(
        anchored_preview_offset(0.0, 0, 2280, 1140, ScrollDirection::Up, 1140.0, 0.5),
        0.0
    );
}

#[test]
fn downward_growth_only_follows_when_the_view_was_at_the_bottom() {
    assert_eq!(
        anchored_preview_offset(800.0, 1000, 1200, 0, ScrollDirection::Down, 200.0, 1.0),
        1000.0
    );
    assert_eq!(
        anchored_preview_offset(300.0, 1000, 1200, 0, ScrollDirection::Down, 200.0, 1.0),
        300.0
    );
}

#[test]
fn fullscreen_preview_stays_above_the_toolbar() {
    let display = Bounds::new(point(px(0.), px(0.)), size(px(1920.), px(1080.)));
    let selection = Bounds::new(point(px(0.), px(0.)), display.size);
    let bar = scroll_bar_bounds(display, selection);
    let preview = scroll_preview_bounds(display, selection, bar);

    assert_eq!(bar.origin.x, px(1920. - SCROLL_BAR_SIZE.0));
    assert_eq!(bar.origin.y, px(1080. - SCROLL_BAR_EXPANDED_HEIGHT - 8.));
    assert!(
        bar.origin.y + px(SCROLL_BAR_EXPANDED_HEIGHT) <= display.origin.y + display.size.height
    );
    assert_eq!(
        preview.size.height,
        px(PREVIEW_CONTENT_WIDTH * 1080.0 / 1920.0 + PREVIEW_CHROME_HEIGHT).max(px(220.))
    );
    assert!(!preview.intersects(&bar));
    assert!(preview.origin.y >= display.origin.y + px(16.));
    assert!(preview.origin.y + preview.size.height + px(10.) <= bar.origin.y);
    assert!(preview.origin.x + preview.size.width <= display.origin.x + display.size.width);
}

#[test]
fn scroll_bar_bounds_reserves_room_for_warning_row_near_bottom() {
    let display = Bounds::new(point(px(0.), px(0.)), size(px(1920.), px(1080.)));
    // 50 px left below selection fits 36 + 8 = 44 px, but would clip when expanded to 64 px.
    let selection = Bounds::new(point(px(200.), px(200.)), size(px(600.), px(830.)));
    let bar = scroll_bar_bounds(display, selection);
    assert_eq!(bar.origin.y, px(200. - 8. - SCROLL_BAR_SIZE.1));
    assert!(bar.origin.y + px(SCROLL_BAR_EXPANDED_HEIGHT) <= display.size.height);
}

#[test]
fn scroll_status_info_formats_warnings_success_and_capturing() {
    let mut snap = ScrollSnapshot {
        started: true,
        status: ScrollStatus::Capturing,
        ..Default::default()
    };
    let capturing = scroll_status_info(&snap);
    assert_eq!(capturing.tone, ScrollStatusTone::Active);
    assert!(capturing.warning.is_none());

    snap.warning = Some(ScrollWarning::TooFast);
    let too_fast = scroll_status_info(&snap);
    assert_eq!(too_fast.tone, ScrollStatusTone::Warning);
    assert!(too_fast.warning.is_some());
    assert_eq!(too_fast.label, too_fast.warning.clone().unwrap());

    snap.warning = Some(ScrollWarning::LowTexture);
    let low_tex = scroll_status_info(&snap);
    assert_eq!(low_tex.tone, ScrollStatusTone::Warning);
    assert!(low_tex.warning.is_some());

    snap.warning = None;
    snap.status = ScrollStatus::ReachedEnd;
    let reached = scroll_status_info(&snap);
    assert_eq!(reached.tone, ScrollStatusTone::Success);
    assert!(reached.warning.is_none());
}

#[test]
fn side_preview_keeps_its_selection_alignment_on_offset_displays() {
    let display = Bounds::new(point(px(-1920.), px(0.)), size(px(1920.), px(1080.)));
    let selection = Bounds::new(point(px(100.), px(100.)), size(px(600.), px(500.)));
    let bar = scroll_bar_bounds(display, selection);
    let preview = scroll_preview_bounds(display, selection, bar);

    assert_eq!(
        preview.origin.x,
        display.origin.x + selection.origin.x + selection.size.width + px(10.)
    );
    assert_eq!(preview.origin.y, display.origin.y + selection.origin.y);
    assert!(!preview.intersects(&bar));
}

#[test]
fn upward_growth_preserves_the_viewed_content() {
    assert_eq!(
        anchored_preview_offset(0.0, 1000, 1200, 200, ScrollDirection::Up, 200.0, 1.0),
        0.0
    );
    assert_eq!(
        anchored_preview_offset(300.0, 1000, 1200, 200, ScrollDirection::Up, 200.0, 1.0),
        500.0
    );
}

#[test]
fn sticky_margin_shrink_preserves_the_viewed_content() {
    assert_eq!(
        anchored_preview_offset(500.0, 1200, 1000, -200, ScrollDirection::Down, 200.0, 1.0),
        300.0
    );
    assert_eq!(
        anchored_preview_offset(500.0, 1200, 1000, -200, ScrollDirection::Up, 200.0, 1.0),
        300.0
    );
}

#[test]
fn synced_preview_offset_locks_to_live_viewport_edge() {
    // Downward scroll at canvas bottom locks flush to max_top.
    assert_eq!(
        synced_preview_offset(1000, 500, 1500, ScrollDirection::Down, 200.0, 0.5),
        550.0
    );
    // Downward scroll after scrolling back to mid-canvas follows viewport bottom.
    assert_eq!(
        synced_preview_offset(400, 500, 1500, ScrollDirection::Down, 200.0, 0.5),
        250.0
    );
    // Upward scroll at canvas top locks to 0.
    assert_eq!(
        synced_preview_offset(0, 500, 1500, ScrollDirection::Up, 200.0, 0.5),
        0.0
    );
    // Upward scroll in mid-canvas follows viewport top.
    assert_eq!(
        synced_preview_offset(300, 500, 1500, ScrollDirection::Up, 200.0, 0.5),
        150.0
    );
}

#[test]
fn preview_display_height_tracks_rendered_tile_without_bottom_gap() {
    let tile = CachedPreviewTile {
        revision: 1,
        source_start: 400,
        source_rows: 800,
        total_height: 1200,
        image: Arc::new(RgbaImage::new(1, 1)),
        render: session::render_image(&RgbaImage::new(1, 1)),
        width: 1,
    };
    assert_eq!(preview_display_height(Some(&tile), 1560), 1200);
    assert_eq!(preview_display_height(Some(&tile), 1100), 1100);
    assert_eq!(preview_display_height(None, 1560), 1560);
}

#[test]
fn follow_live_preview_request_stays_stable_as_height_grows() {
    let first = desired_preview_request(true, 100.0, 300.0, 0.5, 1200);
    let second = desired_preview_request(true, 450.0, 300.0, 0.5, 2400);
    assert_eq!(first, second);
    assert!(first.2);
    let manual = desired_preview_request(false, 450.0, 300.0, 0.5, 2400);
    assert!(!manual.2);
    assert_ne!(manual.0, 0);
}

#[test]
fn scroll_bar_resizes_when_content_width_or_height_changes() {
    let initial = size(px(SCROLL_BAR_SIZE.0), px(SCROLL_BAR_SIZE.1));
    assert!(!should_resize_scroll_bar(initial, size(px(0.), px(36.))));
    assert!(!should_resize_scroll_bar(initial, size(px(586.2), px(36.1))));
    assert!(should_resize_scroll_bar(initial, size(px(644.), px(36.))));
    assert!(should_resize_scroll_bar(initial, size(px(480.), px(36.))));
    assert!(should_resize_scroll_bar(
        initial,
        size(px(SCROLL_BAR_SIZE.0), px(SCROLL_BAR_EXPANDED_HEIGHT))
    ));
}
