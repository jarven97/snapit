use super::*;
use super::canvas::*;


#[test]
fn checkerboard_keeps_clear_lightness_separation_in_light_and_dark_themes() {
    let light_bg = Hsla {
        h: 0.0,
        s: 0.0,
        l: 1.0,
        a: 1.0,
    };
    let dark_bg = Hsla {
        h: 0.0,
        s: 0.0,
        l: 0.1,
        a: 1.0,
    };
    let (ll, ld) = checkerboard_colors(light_bg, dark_bg);
    assert!(ll.l - ld.l >= 0.08);
    assert!(ll.l <= 0.75 && ld.l >= 0.45);

    let (dl, dd) = checkerboard_colors(dark_bg, light_bg);
    assert!(dl.l - dd.l >= 0.06);
    assert!(dl.l <= 0.35 && dd.l >= 0.10);
}

#[test]
fn inverse_stamp_delta_accounts_for_zoom_scale_and_rotation() {
    let (dx, dy) = inverse_stamp_delta(0.0, 20.0, 2.0, 1.0, 90.0);
    assert!((dx - 10.0).abs() < 1e-4);
    assert!(dy.abs() < 1e-4);

    let (dx, dy) = inverse_stamp_delta(30.0, -15.0, 1.5, 2.0, 0.0);
    assert!((dx - 10.0).abs() < 1e-4);
    assert!((dy - -5.0).abs() < 1e-4);
}

#[test]
fn pinch_zoom_scales_relatively_and_stays_in_range() {
    assert!((pinch_zoom(1.0, 0.1) - 1.1).abs() < 1e-5);
    assert!((pinch_zoom(2.0, -0.5) - 1.0).abs() < 1e-5);
    assert_eq!(pinch_zoom(3.9, 0.5), 4.0);
    assert_eq!(pinch_zoom(0.3, -0.9), 0.25);
    assert_eq!(pinch_zoom(1.0, -5.0), 0.25);
}

#[test]
fn snap_axis_snaps_within_threshold_and_ignores_distant_edges() {
    let siblings = vec![WorldBox {
        x: 100.0,
        y: 50.0,
        width: 80.0,
        height: 40.0,
    }];
    let (delta, guide) = snap_axis(103.0, 40.0, &siblings, true, 5.0);
    assert!((delta - -3.0).abs() < 1e-4);
    assert_eq!(guide, Some(100.0));

    let (delta_far, guide_far) = snap_axis(110.0, 40.0, &siblings, true, 5.0);
    assert_eq!(delta_far, 0.0);
    assert_eq!(guide_far, None);
}

#[test]
fn align_operations_arrange_elements_accurately() {
    let mut e1 = WatermarkElement::new_text("el-1", "A");
    e1.x = 20.0;
    e1.y = 50.0;
    let mut e2 = WatermarkElement::new_text("el-2", "B");
    e2.x = 60.0;
    e2.y = 10.0;
    let mut elements = vec![e1, e2];
    let sizes = vec![(40.0, 20.0), (80.0, 40.0)];

    apply_align_op(&mut elements, &sizes, AlignOp::CenterH);
    assert_eq!(elements[0].x, 60.0);
    assert_eq!(elements[1].x, 40.0);

    apply_align_op(&mut elements, &sizes, AlignOp::Column);
    assert_eq!(elements[1].y, 10.0);
    assert_eq!(elements[0].y, 60.0);
}

#[test]
fn pending_imports_are_removed_on_drop_but_saved_references_survive() {
    let directory = std::env::temp_dir().join(format!(
        "snapit-watermark-assets-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    std::fs::create_dir_all(&directory).unwrap();
    let pending = directory.join("pending.png");
    let existing = directory.join("existing.png");
    std::fs::write(&pending, b"pending").unwrap();
    std::fs::write(&existing, b"existing").unwrap();

    let mut watermark = snapit_store::WatermarkConfig::default();
    let mut preset = WatermarkPreset::default();
    preset.elements = vec![snapit_store::WatermarkElement::new_image(
        "saved-image",
        "existing.png",
        120.0,
    )];
    let mut saved_template = snapit_store::WatermarkTemplate::default();
    saved_template.name = "Saved".into();
    saved_template.preset = preset;
    watermark.templates.insert("saved".into(), saved_template);
    let mut assets = PendingWatermarkAssets::new(&watermark);
    assets.track(&directory, "pending.png".into());
    assets.track(&directory, "existing.png".into());
    drop(assets);
    assert!(!pending.exists());
    assert!(existing.exists());
    let _ = std::fs::remove_dir_all(&directory);
}

#[test]
fn saving_retains_referenced_imports_and_clears_pending_cleanup() {
    let directory = std::env::temp_dir().join(format!(
        "snapit-watermark-saved-assets-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    std::fs::create_dir_all(&directory).unwrap();
    for name in ["used.png", "unused.png"] {
        std::fs::write(directory.join(name), b"image").unwrap();
    }
    let mut assets = PendingWatermarkAssets::new(&snapit_store::WatermarkConfig::default());
    assets.track(&directory, "used.png".into());
    assets.track(&directory, "unused.png".into());
    assets.cleanup(&BTreeSet::from(["used.png".into()]));
    assert!(directory.join("used.png").exists());
    assert!(!directory.join("unused.png").exists());
    assert!(assets.names.is_empty());
    drop(assets);
    assert!(directory.join("used.png").exists());
    let _ = std::fs::remove_dir_all(&directory);
}

#[test]
fn successful_replacement_keeps_its_managed_image() {
    let directory = std::env::temp_dir().join(format!(
        "snapit-watermark-replaced-assets-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    std::fs::create_dir_all(&directory).unwrap();
    for name in ["replacement.png", "undo.png", "redo.png", "slider.png"] {
        std::fs::write(directory.join(name), b"image").unwrap();
    }
    let mut assets = PendingWatermarkAssets::new(&snapit_store::WatermarkConfig::default());
    for name in ["replacement.png", "undo.png", "redo.png", "slider.png"] {
        assets.track(&directory, name.into());
    }
    let image_preset = |name: &str| {
        let mut preset = WatermarkPreset::default();
        preset.elements = vec![snapit_store::WatermarkElement::new_image(
            "image", name, 120.0,
        )];
        preset
    };
    let preset = image_preset("replacement.png");
    let undo = image_preset("undo.png");
    let redo = image_preset("redo.png");
    let slider = image_preset("slider.png");
    assets.cleanup(&watermark_retained_references(
        &preset,
        &[undo],
        &[redo],
        Some(&slider),
    ));
    drop(assets);
    for name in ["replacement.png", "undo.png", "redo.png", "slider.png"] {
        assert!(directory.join(name).exists());
    }
    let _ = std::fs::remove_dir_all(&directory);
}

#[test]
fn starters_and_preset_validation_are_valid() {
    for starter in WatermarkStarter::ALL {
        assert!(preset_is_valid(&starter.preset()));
    }
    let mut preset = WatermarkPreset::default();
    preset.elements[0].text.content = "   ".into();
    assert!(!preset_is_valid(&preset));
}
