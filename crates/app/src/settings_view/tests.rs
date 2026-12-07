use gpui_kit::{Bounds, SharedString, point, px, size};
use snapit_capture::RgbaImage;
use snapit_recorder::{CLICK_DURATION, ClickEffect};
use snapit_store::{WatermarkPreset, WatermarkTarget};

use super::click_effect::{
    CLICK_EFFECT_GROUPS, CLICK_EFFECT_LABELS, CLICK_PREVIEW_RESTORE_DELAY, click_preview_center,
    click_preview_is_current, click_preview_progress, preview_local_position,
};
use super::watermark::{
    WATERMARK_PREVIEW_FRAME_HEIGHT, WATERMARK_PREVIEW_FRAME_WIDTH, build_watermark_preview,
    import_watermark_image, watermark_editor_keywords, watermark_image_dimensions,
    watermark_image_versions, watermark_preview_size, watermark_target_label,
};
use super::SettingsPage;

#[test]
fn every_grouped_click_effect_has_one_card_label() {
    let labels = CLICK_EFFECT_GROUPS
        .iter()
        .flat_map(|(group, _)| group.effects().iter())
        .copied()
        .collect::<Vec<_>>();
    assert_eq!(labels.len(), ClickEffect::ALL.len());
    for effect in ClickEffect::ALL {
        assert_eq!(
            CLICK_EFFECT_LABELS
                .iter()
                .filter(|(candidate, _)| *candidate == effect)
                .count(),
            1
        );
        assert!(labels.contains(&effect));
    }
}

#[test]
fn click_preview_starts_immediately_and_plays_one_full_effect() {
    assert_eq!(click_preview_progress(0.0), 0.0);
    assert!((click_preview_progress(0.18) - 0.18).abs() < 1e-6);
    assert_eq!(click_preview_progress(0.5), 0.5);
    assert_eq!(click_preview_progress(1.0), 1.0);
}

#[test]
fn click_preview_thumbnail_returns_to_a_centered_rest_state() {
    assert_eq!(click_preview_center(), point(px(28.), px(28.)));
    assert!(CLICK_PREVIEW_RESTORE_DELAY > CLICK_DURATION);
}

#[test]
fn only_the_latest_click_can_restore_the_idle_thumbnail() {
    let center = click_preview_center();
    assert!(!click_preview_is_current(None, ClickEffect::Ring, 1));
    assert!(click_preview_is_current(
        Some((ClickEffect::Ring, 1, center)),
        ClickEffect::Ring,
        1,
    ));
    assert!(!click_preview_is_current(
        Some((ClickEffect::Ring, 2, center)),
        ClickEffect::Ring,
        1,
    ));
    assert!(!click_preview_is_current(
        Some((ClickEffect::Dot, 1, center)),
        ClickEffect::Ring,
        1,
    ));
}

#[test]
fn watermark_preview_keeps_a_wide_frame_and_undistorted_canvases() {
    assert!(
        (WATERMARK_PREVIEW_FRAME_WIDTH / WATERMARK_PREVIEW_FRAME_HEIGHT - 16. / 9.).abs()
            < 0.0001
    );
    for (target, ratio, expected) in [
        (WatermarkTarget::Screenshot, 2.0, (512., 256.)),
        (WatermarkTarget::Animation, 1.0, (288., 288.)),
        (WatermarkTarget::Video, 16. / 9., (512., 288.)),
    ] {
        let (width, height) = watermark_preview_size(
            target,
            WATERMARK_PREVIEW_FRAME_WIDTH,
            WATERMARK_PREVIEW_FRAME_HEIGHT,
        );
        assert!(width <= WATERMARK_PREVIEW_FRAME_WIDTH);
        assert!(height <= WATERMARK_PREVIEW_FRAME_HEIGHT);
        assert!((width / height - ratio).abs() < 0.0001);
        assert!((width - expected.0).abs() < 0.0001);
        assert!((height - expected.1).abs() < 0.0001);
    }
}

#[test]
fn watermark_search_keywords_keep_editor_fields_discoverable() {
    let keywords = watermark_editor_keywords();
    assert!(keywords.iter().any(|keyword| keyword == "watermark"));
    assert!(keywords.iter().any(|keyword| keyword == "水印"));

    for label in [
        t!("settings.watermark.kind"),
        t!("settings.watermark.placement"),
        t!("settings.watermark.margin_x"),
        t!("settings.watermark.rotation"),
        t!("settings.watermark.tiled"),
        t!("settings.watermark.text.content"),
        t!("settings.watermark.image.source"),
        t!("settings.watermark.preview"),
    ] {
        let label: SharedString = label.to_string().into();
        assert!(keywords.contains(&label));
    }
    for target in WatermarkTarget::ALL {
        assert!(keywords.contains(&watermark_target_label(target)));
    }
}

#[test]
fn watermark_preview_uses_the_shared_text_rasterizer() {
    let mut preset = WatermarkPreset::default();
    preset.elements[0].text.color = 0xFA_CC_15;
    preset.elements[0].opacity = 1.0;
    let preview = build_watermark_preview(
        WatermarkTarget::Screenshot,
        &preset,
        std::path::Path::new("."),
    )
    .unwrap();
    let bytes = preview.as_bytes(0).unwrap();
    assert!(
        bytes.as_chunks::<4>().0.iter().any(|pixel| {
            pixel[0] < 80 && pixel[1] > 180 && pixel[2] > 220 && pixel[3] == 255
        })
    );
}

#[test]
fn watermark_preview_reports_an_unmanaged_image_source() {
    let mut preset = WatermarkPreset::default();
    preset.elements = vec![snapit_store::WatermarkElement::new_image(
        "el-1",
        "../outside.png",
        120.0,
    )];
    let error = build_watermark_preview(
        WatermarkTarget::Screenshot,
        &preset,
        std::path::Path::new("."),
    )
    .unwrap_err();
    assert!(error.contains("managed file name"));
}

#[test]
fn watermark_file_import_persists_the_exact_bytes_it_validated() {
    let directory = std::env::temp_dir().join(format!(
        "snapit-watermark-import-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    std::fs::create_dir_all(&directory).unwrap();
    let source = directory.join("source.jpg");
    let original = RgbaImage::from_pixel(3, 2, image::Rgba([20, 40, 60, 255]));
    let mut bytes = std::io::Cursor::new(Vec::new());
    original
        .write_to(&mut bytes, image::ImageFormat::Png)
        .unwrap();
    let expected = bytes.into_inner();
    std::fs::write(&source, &expected).unwrap();
    let managed = directory.join("managed");
    let (name, width, height) = import_watermark_image(&source, &managed).unwrap();
    assert_eq!((width, height), (3, 2));
    assert_eq!(std::fs::read(managed.join(name)).unwrap(), expected);
    let _ = std::fs::remove_dir_all(&directory);
}

#[test]
fn watermark_import_rejects_oversized_dimensions_before_decoding() {
    let directory = std::env::temp_dir().join(format!(
        "snapit-watermark-dimensions-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    std::fs::create_dir_all(&directory).unwrap();
    let image = RgbaImage::new(1, 8193);
    let mut bytes = std::io::Cursor::new(Vec::new());
    image.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
    let bytes = bytes.into_inner();
    let error = watermark_image_dimensions(&bytes).unwrap_err();
    assert!(error.to_string().contains("dimensions"));
    let source = directory.join("source.png");
    std::fs::write(&source, &bytes).unwrap();
    assert!(import_watermark_image(&source, &directory.join("managed")).is_err());
    assert!(!directory.join("managed").exists());
    let _ = std::fs::remove_dir_all(&directory);
}

#[test]
fn watermark_preview_identity_changes_when_a_managed_image_is_replaced() {
    let directory = std::env::temp_dir().join(format!(
        "snapit-watermark-version-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    std::fs::create_dir_all(&directory).unwrap();
    let mut preset = WatermarkPreset::default();
    preset.elements = vec![snapit_store::WatermarkElement::new_image(
        "el-1",
        "managed.png",
        120.0,
    )];
    let path = directory.join("managed.png");
    std::fs::write(&path, b"first").unwrap();
    let first = watermark_image_versions(&preset, &directory);
    std::fs::write(&path, b"second version").unwrap();
    let second = watermark_image_versions(&preset, &directory);
    assert_ne!(first, second);
    let _ = std::fs::remove_dir_all(&directory);
}

#[test]
fn click_preview_maps_each_click_to_its_position_in_the_canvas() {
    let bounds = Bounds::new(point(px(100.), px(200.)), size(px(64.), px(64.)));
    assert_eq!(
        preview_local_position(point(px(112.), px(233.)), Some(bounds)),
        Some(point(px(12.), px(33.)))
    );
    assert_eq!(
        preview_local_position(point(px(150.), px(210.)), Some(bounds)),
        Some(point(px(50.), px(10.)))
    );
    assert_eq!(
        preview_local_position(point(px(99.), px(210.)), Some(bounds)),
        None
    );
}

#[test]
fn settings_page_indices_match_render_order() {
    assert_eq!(SettingsPage::General.index(), 0);
    assert_eq!(SettingsPage::Hotkeys.index(), 1);
    assert_eq!(SettingsPage::Capture.index(), 2);
    assert_eq!(SettingsPage::Watermark.index(), 3);
    assert_eq!(SettingsPage::Recording.index(), 4);
    assert_eq!(SettingsPage::Ocr.index(), 5);
    assert_eq!(SettingsPage::History.index(), 6);
    assert_eq!(SettingsPage::About.index(), 7);
}

#[test]
fn toolbar_two_block_drag_and_drop_rules_reorder_hide_restore_and_group() {
    use super::toolbar_editor::{ToolbarDragPayload, apply_drop_on_pool, apply_drop_on_top};
    use snapit_store::{ToolbarConfig, ToolbarItem, ToolbarSlot};

    let mut tb = ToolbarConfig::default();
    let copy_ix = tb
        .slots
        .iter()
        .position(|slot| *slot == ToolbarSlot::Item(ToolbarItem::Copy))
        .unwrap();

    // Dragging an item left/right inside top block, or onto itself.
    assert!(!apply_drop_on_top(
        &mut tb,
        ToolbarDragPayload::ToolbarSlot {
            slot_ix: copy_ix,
            slot: ToolbarSlot::Item(ToolbarItem::Copy),
        },
        copy_ix,
        false,
    ));
    assert!(apply_drop_on_top(
        &mut tb,
        ToolbarDragPayload::ToolbarSlot {
            slot_ix: copy_ix,
            slot: ToolbarSlot::Item(ToolbarItem::Copy),
        },
        0,
        false,
    ));
    assert_eq!(tb.slots[0], ToolbarSlot::Item(ToolbarItem::Copy));
    assert!(apply_drop_on_top(
        &mut tb,
        ToolbarDragPayload::ToolbarSlot {
            slot_ix: 0,
            slot: ToolbarSlot::Item(ToolbarItem::Copy),
        },
        2,
        false,
    ));
    assert_eq!(tb.slots[2], ToolbarSlot::Item(ToolbarItem::Copy));

    // Dragging item from top block to bottom pool hides it.
    assert!(apply_drop_on_pool(
        &mut tb,
        ToolbarDragPayload::ToolbarSlot {
            slot_ix: 2,
            slot: ToolbarSlot::Item(ToolbarItem::Copy),
        },
        None,
    ));
    assert_eq!(tb.hidden, vec![ToolbarItem::Copy]);

    // Dragging hidden item back to a specific top slot restores it there.
    assert!(apply_drop_on_top(
        &mut tb,
        ToolbarDragPayload::HiddenItem(ToolbarItem::Copy),
        1,
        false,
    ));
    assert_eq!(tb.slots[1], ToolbarSlot::Item(ToolbarItem::Copy));
    assert!(tb.hidden.is_empty());

    // Dragging More to bottom pool disables show_more; dragging it back enables and places it.
    let more_ix = tb
        .slots
        .iter()
        .position(|slot| *slot == ToolbarSlot::More)
        .unwrap();
    assert!(apply_drop_on_pool(
        &mut tb,
        ToolbarDragPayload::ToolbarSlot {
            slot_ix: more_ix,
            slot: ToolbarSlot::More,
        },
        None,
    ));
    assert!(!tb.show_more);
    assert!(apply_drop_on_top(
        &mut tb,
        ToolbarDragPayload::HiddenMore,
        2,
        false,
    ));
    assert!(tb.show_more);
    assert_eq!(tb.slots[2], ToolbarSlot::More);

    // Dragging NewDivider onto slot 1 inserts divider before slot 1; trailing divider is ignored.
    let end_ix = tb.slots.len();
    assert!(!apply_drop_on_top(
        &mut tb,
        ToolbarDragPayload::NewDivider,
        end_ix,
        true,
    ));
    assert!(apply_drop_on_top(
        &mut tb,
        ToolbarDragPayload::NewDivider,
        1,
        false,
    ));
    assert_eq!(tb.slots[1], ToolbarSlot::Divider);

    // Dragging a Divider down to bottom pool removes it.
    assert!(apply_drop_on_pool(
        &mut tb,
        ToolbarDragPayload::ToolbarSlot {
            slot_ix: 1,
            slot: ToolbarSlot::Divider,
        },
        None,
    ));
    assert_ne!(tb.slots[1], ToolbarSlot::Divider);
}
