use std::time::Instant;

use super::export::{compose_at_positions, stitch_vertical};
use super::frame::{rgba_to_bgra, sample_block, swap_rgba_bgra_chunk};
use super::hover::{
    HOVER_WHEEL_INTERVAL, Hover, HoverElement, is_snappable, preferred_level, preserved_level,
    region_bounds, snap_window_region, wheel_dial, wheel_step_allowed, window_index_at,
    with_fullscreen_level,
};
use super::selection::{
    ResizeHandle, Selection, resized_bounds, selection_click_bounds, selection_click_window,
};
use gpui_kit::{Bounds, Pixels, point, px, size};
use snapit_capture::{ElementRole, Region, RgbaImage, WindowInfo};

fn bounds() -> Bounds<Pixels> {
    Bounds::new(point(px(10.), px(20.)), size(px(100.), px(80.)))
}

#[test]
fn empty_desktop_click_falls_back_to_the_full_display() {
    let display = Bounds::new(point(px(0.), px(0.)), size(px(1200.), px(800.)));
    assert_eq!(selection_click_bounds(None, None, display), display);

    let window = bounds();
    assert_eq!(selection_click_bounds(None, Some(window), display), window);
    assert_eq!(
        selection_click_bounds(Some(window), Some(display), display),
        window
    );
}

#[test]
fn empty_desktop_drag_ignores_the_full_display_click_fallback() {
    let display = Bounds::new(point(px(0.), px(0.)), size(px(1200.), px(800.)));
    let selection = Selection {
        frame_ix: 0,
        anchor: point(px(100.), px(100.)),
        head: point(px(240.), px(180.)),
        dragging: true,
        click_bounds: Some(display),
        click_window: None,
        window: None,
        resize: None,
    };
    assert!(selection.is_meaningful());
    assert_eq!(
        selection.bounds(),
        Bounds::new(point(px(100.), px(100.)), size(px(140.), px(80.)))
    );
}

#[test]
fn click_window_matches_only_whole_window_selection() {
    let win_bounds = bounds();
    let window = WindowInfo::new(Region::new(10.0, 20.0, 100.0, 80.0), 42, 7);
    assert_eq!(
        selection_click_window(win_bounds, Some((window, win_bounds))),
        Some(window)
    );
    // Hovering an inner UI control must not snap to single-window recording.
    let sub_element = Bounds::new(point(px(20.), px(30.)), size(px(40.), px(24.)));
    assert_eq!(
        selection_click_window(sub_element, Some((window, win_bounds))),
        None
    );
    // Scrolling out to full display clears the single-window target.
    let display = Bounds::new(point(px(0.), px(0.)), size(px(1200.), px(800.)));
    assert_eq!(
        selection_click_window(display, Some((window, win_bounds))),
        None
    );
    // A zero native handle is never a valid single-window target.
    let zero_id = WindowInfo::new(Region::new(10.0, 20.0, 100.0, 80.0), 0, 7);
    assert_eq!(
        selection_click_window(win_bounds, Some((zero_id, win_bounds))),
        None
    );
}

#[test]
fn wheel_dial_keeps_direction_across_same_direction_ticks() {
    // First tick always widens, whichever way the wheel turns.
    let mut outward = wheel_dial(None, true, -1.);
    assert!(outward);
    let mut last = Some(-1.);
    // Same-direction ticks keep widening (old code also did this).
    outward = wheel_dial(last, outward, -1.);
    assert!(outward);
    // Reversing flips to narrowing.
    outward = wheel_dial(last, outward, 1.);
    assert!(!outward);
    last = Some(1.);
    // Key regression: continuing the SAME (now inward) direction must keep
    // narrowing. The old adjacent-delta comparison flipped back outward
    // here, so a continuous scroll could only ever widen.
    outward = wheel_dial(last, outward, 1.);
    assert!(!outward, "continuous scroll must keep narrowing");
    outward = wheel_dial(last, outward, 1.);
    assert!(!outward);
    // Reversing again widens.
    outward = wheel_dial(last, outward, -1.);
    assert!(outward);
}

#[test]
fn wheel_steps_are_paced_but_reversals_are_immediate() {
    let now = Instant::now();
    assert!(wheel_step_allowed(None, -1.0, None, now));
    assert!(!wheel_step_allowed(
        Some(-1.0),
        -1.0,
        Some(now),
        now + HOVER_WHEEL_INTERVAL / 2
    ));
    assert!(wheel_step_allowed(
        Some(-1.0),
        -1.0,
        Some(now),
        now + HOVER_WHEEL_INTERVAL
    ));
    assert!(wheel_step_allowed(
        Some(-1.0),
        1.0,
        Some(now),
        now + HOVER_WHEEL_INTERVAL / 2
    ));
}

#[test]
fn tiny_elements_are_not_snappable() {
    let element = |width: f32, height: f32| {
        Bounds::new(point(px(0.), px(0.)), size(px(width), px(height)))
    };
    assert!(!is_snappable(&element(12.0, 12.0)));
    assert!(is_snappable(&element(16.0, 16.0)));
    assert!(!is_snappable(&element(15.9, 40.0)));
    assert!(!is_snappable(&element(40.0, 15.9)));
    assert!(is_snappable(&element(40.0, 24.0)));
}

#[test]
fn preview_starts_at_the_first_control() {
    let element = |role| HoverElement {
        bounds: Bounds::new(point(px(0.), px(0.)), size(px(20.), px(20.))),
        role,
    };
    let chain = [
        element(ElementRole::Text),
        element(ElementRole::Container),
        element(ElementRole::Control),
        element(ElementRole::Container),
    ];
    assert_eq!(preferred_level(chain.iter()), 2);
    let no_control = [element(ElementRole::Text), element(ElementRole::Container)];
    assert_eq!(preferred_level(no_control.iter()), 0);
}

#[test]
fn keeps_the_scrolled_level_across_chain_changes() {
    let rect = |x: f32, y: f32, width: f32, height: f32| {
        Bounds::new(point(px(x), px(y)), size(px(width), px(height)))
    };
    let window = rect(0., 0., 300., 200.);
    let levels = [rect(10., 10., 50., 20.), rect(5., 5., 200., 100.), window];
    // The pointer drifted, but the highlighted container is still in the
    // rebuilt chain, so the preview stays on it instead of jumping back.
    assert_eq!(
        preserved_level(&levels, Some(rect(5.2, 5., 199.8, 100.2)), 0),
        1
    );
    // A rectangle from another element falls back to the preferred level.
    assert_eq!(
        preserved_level(&levels, Some(rect(800., 800., 10., 10.)), 0),
        0
    );
    assert_eq!(preserved_level(&levels, None, 0), 0);
    // The whole window is always the topmost level.
    assert_eq!(preserved_level(&levels, Some(window), 0), 2);
}

#[test]
fn wheel_chain_ends_at_the_whole_display() {
    let rect = |x: f32, y: f32, width: f32, height: f32| {
        Bounds::new(point(px(x), px(y)), size(px(width), px(height)))
    };
    let display = size(px(800.), px(600.));
    let window = rect(0., 0., 300., 200.);
    let levels = with_fullscreen_level(vec![rect(10., 10., 50., 20.), window], display);
    assert_eq!(levels.len(), 3);
    assert_eq!(levels[1], window, "window stays right below full screen");
    assert_eq!(levels[2], Bounds::new(point(px(0.), px(0.)), display));
    let outermost = Hover {
        frame_ix: 0,
        window_id: 1,
        single_window_bounds: Some(window),
        levels: levels.clone(),
        level: levels.len() - 1,
    };
    assert_eq!(outermost.bounds(), levels[2]);
    // A window that already spans the display is not duplicated.
    let full = Bounds::new(point(px(0.), px(0.)), display);
    assert_eq!(with_fullscreen_level(vec![full], display).len(), 1);
}

#[test]
fn stitched_regions_stack_without_overlap() {
    let red = RgbaImage::from_pixel(2, 2, image::Rgba([255, 0, 0, 255]));
    let green = RgbaImage::from_pixel(1, 1, image::Rgba([0, 255, 0, 255]));
    let stitched = stitch_vertical(vec![red, green]);
    assert_eq!(stitched.dimensions(), (2, 3));
    assert_eq!(stitched.get_pixel(0, 0), &image::Rgba([255, 0, 0, 255]));
    assert_eq!(stitched.get_pixel(1, 1), &image::Rgba([255, 0, 0, 255]));
    assert_eq!(stitched.get_pixel(0, 2), &image::Rgba([0, 255, 0, 255]));
    // The shorter image leaves the remaining width transparent.
    assert_eq!(stitched.get_pixel(1, 2), &image::Rgba([0, 0, 0, 0]));
}

#[test]
fn positioned_regions_keep_their_offsets() {
    let red = RgbaImage::from_pixel(2, 2, image::Rgba([255, 0, 0, 255]));
    let green = RgbaImage::from_pixel(2, 2, image::Rgba([0, 255, 0, 255]));
    let crops = vec![
        (
            Bounds::new(point(px(10.), px(20.)), size(px(2.), px(2.))),
            red,
        ),
        (
            Bounds::new(point(px(15.), px(26.)), size(px(2.), px(2.))),
            green,
        ),
    ];
    let (image, bounds) = compose_at_positions(crops, 1.0);
    assert_eq!(image.dimensions(), (7, 8));
    assert_eq!(bounds.size.width.as_f32(), 7.0);
    assert_eq!(bounds.size.height.as_f32(), 8.0);
    assert_eq!(image.get_pixel(0, 0), &image::Rgba([255, 0, 0, 255]));
    assert_eq!(image.get_pixel(6, 7), &image::Rgba([0, 255, 0, 255]));
    // Between the regions the canvas stays transparent.
    assert_eq!(image.get_pixel(5, 0), &image::Rgba([0, 0, 0, 0]));
    assert_eq!(image.get_pixel(0, 3), &image::Rgba([0, 0, 0, 0]));
}

#[test]
fn positioned_regions_scale_to_physical_pixels() {
    let red = RgbaImage::from_pixel(4, 4, image::Rgba([255, 0, 0, 255]));
    let green = RgbaImage::from_pixel(4, 4, image::Rgba([0, 255, 0, 255]));
    let crops = vec![
        (
            Bounds::new(point(px(10.), px(20.)), size(px(2.), px(2.))),
            red,
        ),
        (
            Bounds::new(point(px(15.), px(20.)), size(px(2.), px(2.))),
            green,
        ),
    ];
    let (image, bounds) = compose_at_positions(crops, 2.0);
    assert_eq!(image.dimensions(), (14, 4));
    assert_eq!(bounds.size.width.as_f32(), 7.0);
    assert_eq!(bounds.size.height.as_f32(), 2.0);
    assert_eq!(image.get_pixel(0, 0), &image::Rgba([255, 0, 0, 255]));
    assert_eq!(image.get_pixel(10, 0), &image::Rgba([0, 255, 0, 255]));
    assert_eq!(image.get_pixel(9, 0), &image::Rgba([0, 0, 0, 0]));
}

#[test]
fn color_sample_clamps_at_the_edges() {
    let image = RgbaImage::from_raw(
        2,
        2,
        vec![
            255, 0, 0, 255, // red
            0, 255, 0, 255, // green
            0, 0, 255, 255, // blue
            255, 255, 255, 255, // white
        ],
    )
    .unwrap();
    let sample = sample_block(&image, 0, 0, 3);
    assert_eq!(sample.center, 0xFF0000);
    assert_eq!(sample.cells[2], 0x00FF00);
    assert_eq!(sample.cells[6], 0x0000FF);
    assert_eq!(sample.cells[8], 0xFFFFFF);
}

#[test]
fn resize_handles_hit_corners_edges_and_ignore_the_interior() {
    assert_eq!(
        ResizeHandle::at(bounds(), point(px(10.), px(20.))),
        Some(ResizeHandle::NorthWest)
    );
    assert_eq!(
        ResizeHandle::at(bounds(), point(px(110.), px(100.))),
        Some(ResizeHandle::SouthEast)
    );
    assert_eq!(
        ResizeHandle::at(bounds(), point(px(60.), px(20.))),
        Some(ResizeHandle::North)
    );
    assert_eq!(
        ResizeHandle::at(bounds(), point(px(110.), px(60.))),
        Some(ResizeHandle::East)
    );
    assert_eq!(ResizeHandle::at(bounds(), point(px(60.), px(60.))), None);
    assert_eq!(ResizeHandle::at(bounds(), point(px(200.), px(60.))), None);
}

#[test]
fn resize_clamps_to_display_and_keeps_minimum() {
    let limit = size(px(200.), px(150.));
    let grown = resized_bounds(
        bounds(),
        ResizeHandle::SouthEast,
        point(px(500.), px(500.)),
        limit,
    );
    assert_eq!(grown.origin.x.as_f32(), 10.0);
    assert_eq!(grown.origin.y.as_f32(), 20.0);
    assert_eq!(grown.size.width.as_f32(), 190.0);
    assert_eq!(grown.size.height.as_f32(), 130.0);

    let shrunk = resized_bounds(bounds(), ResizeHandle::West, point(px(500.), px(0.)), limit);
    assert_eq!(shrunk.size.width.as_f32(), 4.0);

    let expanded = resized_bounds(bounds(), ResizeHandle::North, point(px(0.), px(0.)), limit);
    assert_eq!(expanded.origin.y.as_f32(), 0.0);
    assert_eq!(expanded.size.height.as_f32(), 100.0);
}

fn window(region: Region) -> WindowInfo {
    WindowInfo::new(region, 1, 2)
}

fn window_of(region: Region, id: u64, pid: u32) -> WindowInfo {
    WindowInfo::new(region, id, pid)
}

#[test]
fn fullscreen_app_windows_merge_into_one_snap_target() {
    let display = size(px(2056.), px(1329.));
    // Chrome fullscreen: tab strip, toolbar and page content are separate
    // platform windows of the same process, stacked without gaps.
    let windows = [
        window_of(Region::new(0.0, 43.0, 2056.0, 41.0), 2, 7),
        window_of(Region::new(0.0, 84.0, 2056.0, 81.0), 3, 7),
        window_of(Region::new(0.0, 165.0, 2056.0, 1164.0), 4, 7),
    ];
    let whole = Region::new(0.0, 43.0, 2056.0, 1286.0);
    // From the content area the wheel now reaches the whole browser.
    assert_eq!(snap_window_region(&windows, display, 2), whole);
    // Hovering the toolbar snaps to the same rectangle.
    assert_eq!(snap_window_region(&windows, display, 1), whole);

    let separate_process = [
        window_of(Region::new(0.0, 43.0, 2056.0, 41.0), 2, 7),
        window_of(Region::new(0.0, 84.0, 2056.0, 1245.0), 4, 8),
    ];
    assert_eq!(
        snap_window_region(&separate_process, display, 0),
        Region::new(0.0, 43.0, 2056.0, 41.0)
    );
}

#[test]
fn overlapping_windows_of_one_app_stay_separate() {
    let display = size(px(1000.), px(800.));
    let windows = [
        window_of(Region::new(0.0, 0.0, 500.0, 400.0), 1, 9),
        window_of(Region::new(10.0, 10.0, 500.0, 400.0), 2, 9),
    ];
    assert_eq!(
        snap_window_region(&windows, display, 0),
        Region::new(0.0, 0.0, 500.0, 400.0)
    );
}

#[test]
fn window_hit_test_picks_frontmost() {
    let windows = [
        window(Region::new(10.0, 10.0, 100.0, 100.0)),
        window(Region::new(50.0, 50.0, 100.0, 100.0)),
    ];
    assert_eq!(
        window_index_at(&windows, 1.0, point(px(60.0), px(60.0))),
        Some(0)
    );
    assert_eq!(
        window_index_at(&windows, 1.0, point(px(160.0), px(160.0))),
        None
    );
}

#[test]
fn window_hit_test_scales_and_clamps_to_viewport() {
    let windows = [window(Region::new(100.0, 100.0, 400.0, 400.0))];
    assert_eq!(
        window_index_at(&windows, 2.0, point(px(60.0), px(60.0))),
        Some(0)
    );
    let bounds =
        region_bounds(windows[0].region, 0.0, 0.0, 2.0, size(px(150.0), px(150.0))).unwrap();
    assert_eq!(bounds.origin.x.as_f32(), 50.0);
    assert_eq!(bounds.size.width.as_f32(), 100.0);
    assert_eq!(bounds.size.height.as_f32(), 100.0);
}

#[test]
fn element_bounds_subtract_the_monitor_origin() {
    let bounds = region_bounds(
        Region::new(1100.0, 250.0, 200.0, 100.0),
        1000.0,
        100.0,
        2.0,
        size(px(400.0), px(400.0)),
    )
    .unwrap();
    assert_eq!(bounds.origin.x.as_f32(), 50.0);
    assert_eq!(bounds.origin.y.as_f32(), 75.0);
    assert_eq!(bounds.size.width.as_f32(), 100.0);
    assert_eq!(bounds.size.height.as_f32(), 50.0);
}

#[test]
fn rgba_to_bgra_swaps_red_and_blue() {
    let src = [10, 20, 30, 255, 1, 2, 3, 4];
    let mut dst = [0; 8];
    rgba_to_bgra(&src, &mut dst);
    assert_eq!(dst, [30, 20, 10, 255, 3, 2, 1, 4]);
}

#[test]
fn swap_chunk_keeps_alpha_and_green() {
    let src = [9, 8, 7, 6];
    let mut dst = [0; 4];
    swap_rgba_bgra_chunk(&src, &mut dst);
    assert_eq!(dst, [7, 8, 9, 6]);
}

#[test]
fn rgba_to_bgra_parallel_path_matches_serial() {
    let src: Vec<u8> = (0..1024 * 1024).map(|i| (i % 251) as u8).collect();
    let mut parallel = vec![0u8; src.len()];
    let mut serial = vec![0u8; src.len()];
    rgba_to_bgra(&src, &mut parallel);
    swap_rgba_bgra_chunk(&src, &mut serial);
    assert_eq!(parallel, serial);
}
