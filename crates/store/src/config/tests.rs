use super::*;

#[test]
fn mask_opacity_is_clamped_and_shadow_round_trips() {
    let mut config =
        Config::from_toml("[capture]\nmask_opacity = 250\nselection_shadow = false\n").unwrap();
    assert_eq!(config.capture.mask_opacity, 100);
    assert!(!config.capture.selection_shadow);
    config.capture.mask_opacity = 45;
    config.capture.selection_shadow = true;
    let written = config.to_toml().unwrap();
    let reopened = Config::from_toml(&written).unwrap();
    assert_eq!(reopened.capture.mask_opacity, 45);
    assert!(reopened.capture.selection_shadow);
}

#[test]
fn first_run_writes_defaults() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("nested/config.toml");
    let store = ConfigStore::open(&path).unwrap();
    assert_eq!(store.config(), &Config::default());
    let written = std::fs::read_to_string(&path).unwrap();
    assert_eq!(Config::from_toml(&written).unwrap(), Config::default());
}

#[test]
fn updates_persist_across_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let mut store = ConfigStore::open(&path).unwrap();
    let changed = store
        .update(|config| {
            config.general.theme = ThemePreference::Dark;
            config.hotkeys.screenshot = "Ctrl+Shift+S".into();
            config.capture.image_format = ImageFormat::Jpg;
            config.capture.save_dir = Some(dir.path().join("shots"));
            config.recording.gif_fps = 15;
            config.recording.mp4_fps = 24;
            config.recording.max_duration_secs = 60;
            config.ocr.language = "zh-Hans".into();
            config.history.max_items = 10;
        })
        .unwrap();
    assert!(changed);
    assert!(!store.update(|_| {}).unwrap());

    let reopened = ConfigStore::open(&path).unwrap();
    assert_eq!(reopened.config(), store.config());
    assert_eq!(reopened.config().general.theme, ThemePreference::Dark);
    assert_eq!(reopened.config().capture.image_format, ImageFormat::Jpg);
    assert_eq!(reopened.config().recording.gif_fps, 15);
    assert_eq!(reopened.config().recording.mp4_fps, 24);
}

#[test]
fn failed_update_keeps_the_previous_config_in_memory_and_on_disk() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let mut store = ConfigStore::open(&path).unwrap();
    let before = store.config().clone();
    let disk_before = std::fs::read_to_string(&path).unwrap();

    // `write_atomic` uses config.tmp for config.toml.
    std::fs::create_dir(path.with_extension("tmp")).unwrap();
    let result = store.update(|config| {
        config.general.theme = ThemePreference::Dark;
        config.history.enabled = false;
    });
    assert!(result.is_err());
    assert_eq!(store.config(), &before);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), disk_before);
}

#[test]
fn annotation_defaults_cover_every_tool() {
    let config = AnnotationConfig::default();
    assert_eq!(AnnotationTool::ALL.len(), 7);
    for tool in AnnotationTool::ALL {
        assert_eq!(config.get(tool), tool.default_style());
    }
    let mut changed = config;
    for tool in AnnotationTool::ALL {
        changed.set(
            tool,
            AnnotationStyle {
                color: 0x112233,
                size: 9,
            },
        );
    }
    for tool in AnnotationTool::ALL {
        assert_eq!(changed.get(tool).color, 0x112233, "{tool:?} set");
        assert_eq!(changed.get(tool).size, 9, "{tool:?} set");
    }
    changed.sanitize();
    assert_eq!(changed.get(AnnotationTool::Line).size, 9);
}

#[test]
fn missing_line_style_falls_back_to_defaults() {
    let config =
        Config::from_toml("[annotations.arrow]\ncolor = \"#00FF00\"\nsize = 8\n").unwrap();
    assert_eq!(config.annotations.arrow.color, 0x00FF00);
    assert_eq!(config.annotations.arrow_style, ArrowStyle::Classic);
    assert_eq!(
        config.annotations.line,
        AnnotationTool::Line.default_style()
    );
}

#[test]
fn arrow_style_round_trips_and_falls_back_on_unknown() {
    for style in ArrowStyle::ALL {
        let mut config = Config::default();
        config.annotations.arrow_style = style;
        let written = config.to_toml().unwrap();
        let reopened = Config::from_toml(&written).unwrap();
        assert_eq!(reopened.annotations.arrow_style, style);
    }
    let unknown = Config::from_toml("[annotations]\narrow_style = \"zigzag\"\n").unwrap();
    assert_eq!(unknown.annotations.arrow_style, ArrowStyle::Classic);

    for path in ArrowPath::ALL {
        let mut config = Config::default();
        config.annotations.arrow_path = path;
        let written = config.to_toml().unwrap();
        let reopened = Config::from_toml(&written).unwrap();
        assert_eq!(reopened.annotations.arrow_path, path);
    }
    let unknown_path = Config::from_toml("[annotations]\narrow_path = \"spiral\"\n").unwrap();
    assert_eq!(unknown_path.annotations.arrow_path, ArrowPath::Curve);
}

#[test]
fn a_bad_colour_only_costs_its_own_field() {
    let config = Config::from_toml(
        "[recording]\nmp4_fps = 20\n\
         [annotations.rect]\ncolor = \"ff00\"\nsize = 9\n\
         [annotations.arrow]\ncolor = 16711680\n",
    )
    .unwrap();
    // The rest of the file still loads instead of falling back wholesale.
    assert_eq!(config.recording.mp4_fps, 20);
    assert_eq!(config.recording.gif_fps, RecordingConfig::default().gif_fps);
    assert_eq!(config.annotations.rect.size, 9);
    assert_eq!(
        config.annotations.rect.color,
        AnnotationTool::Rect.default_style().color,
        "an unreadable colour keeps the tool default"
    );
    assert_eq!(
        config.annotations.arrow.color, 0x00_FF_00_00,
        "a decimal colour is still a colour"
    );
}

#[test]
fn a_file_from_before_video_recording_still_binds_it() {
    // Older configs have no `video` key at all; the action must still be
    // reachable rather than silently unbound.
    let config =
        Config::from_toml("[hotkeys]\ngif = \"Alt+Shift+G\"\nocr = \"Alt+Shift+O\"\n").unwrap();
    assert_eq!(config.hotkeys.video, Hotkeys::default().video);
    assert_eq!(config.hotkeys.gif, "Alt+Shift+G");
}

#[test]
fn partial_file_fills_defaults() {
    let config = Config::from_toml("[recording]\ngif_fps = 20\n").unwrap();
    assert_eq!(config.recording.gif_fps, 20);
    assert_eq!(config.recording.mp4_fps, RecordingConfig::default().mp4_fps);
    assert_eq!(
        config.recording.max_duration_secs,
        RecordingConfig::default().max_duration_secs
    );
    assert_eq!(config.hotkeys, Hotkeys::default());
}

#[test]
fn recording_pointer_options_default_on_and_persist_explicit_choices() {
    let defaults = RecordingConfig::default();
    assert!(defaults.captures_cursor);
    assert!(defaults.click_effects);
    assert_eq!(defaults.animation_format, "gif");
    assert_eq!(defaults.click_effect, "ring");
    let old = Config::from_toml("[recording]\ngif_fps = 15\n").unwrap();
    assert!(old.recording.captures_cursor);
    assert!(old.recording.click_effects);
    assert_eq!(old.recording.animation_format, "gif");
    assert_eq!(old.recording.click_effect, "ring");

    let configured = Config::from_toml(
        "[recording]\ncaptures_cursor = false\nclick_effects = false\n\
         animation_format = \"apng\"\nclick_effect = \"burst\"\n",
    )
    .unwrap();
    assert!(!configured.recording.captures_cursor);
    assert!(!configured.recording.click_effects);
    assert_eq!(configured.recording.animation_format, "apng");
    assert_eq!(configured.recording.click_effect, "burst");
    let round_trip = toml::to_string(&configured).unwrap();
    let reloaded = Config::from_toml(&round_trip).unwrap();
    assert_eq!(reloaded.recording, configured.recording);
}

#[test]
fn grouped_click_effects_round_trip_through_config() {
    for effect in RecordingConfig::CLICK_EFFECTS {
        let config =
            Config::from_toml(&format!("[recording]\nclick_effect = \"{effect}\"\n")).unwrap();
        assert_eq!(config.recording.click_effect, *effect);
    }
}

#[test]
fn invalid_animation_and_click_options_fall_back_to_defaults() {
    let config = Config::from_toml(
        "[recording]\nanimation_format = \"webm\"\nclick_effect = \"unknown\"\n",
    )
    .unwrap();
    assert_eq!(config.recording.animation_format, "gif");
    assert_eq!(config.recording.click_effect, "ring");
}

#[test]
fn out_of_range_values_are_clamped() {
    let config = Config::from_toml(
        "[recording]\ngif_fps = 500\nmp4_fps = 500\nmax_duration_secs = 9999\n[history]\nmax_items = 0\n",
    )
    .unwrap();
    assert_eq!(config.recording.gif_fps, 30);
    assert_eq!(config.recording.mp4_fps, 30);
    assert_eq!(config.recording.max_duration_secs, 600);
    // Zero is meaningful for history: it means "keep every capture".
    assert_eq!(config.history.max_items, 0);
}

#[test]
fn zero_duration_means_unlimited() {
    let default = Config::default();
    assert_eq!(default.recording.max_duration_secs, 0);
    let explicit = Config::from_toml("[recording]\nmax_duration_secs = 0\n").unwrap();
    assert_eq!(explicit.recording.max_duration_secs, 0);
}

#[test]
fn corrupt_file_is_backed_up() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(&path, "general = [").unwrap();
    let store = ConfigStore::open(&path).unwrap();
    assert_eq!(store.config(), &Config::default());
    assert!(dir.path().join("config.toml.bak").exists());
    assert!(path.exists());
}

#[test]
fn legacy_general_keys_are_dropped() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(
        &path,
        "[general]\ntheme = \"dark\"\nopen_window_on_launch = true\nshow_dock_icon = true\n",
    )
    .unwrap();
    let store = ConfigStore::open(&path).unwrap();
    assert_eq!(store.config().general.theme, ThemePreference::Dark);
    let written = std::fs::read_to_string(&path).unwrap();
    assert!(
        !written.contains("open_window_on_launch"),
        "legacy key should be stripped on load: {written}"
    );
    assert!(
        !written.contains("show_dock_icon"),
        "removed key should be stripped on load: {written}"
    );
    assert_eq!(
        Config::from_toml(&written).unwrap().general.theme,
        ThemePreference::Dark
    );
}

#[test]
fn animation_and_mp4_frame_rates_are_independent() {
    let mut config = Config::default();
    config.recording.gif_fps = 10;
    config.recording.mp4_fps = 28;
    let written = config.to_toml().unwrap();
    let reopened = Config::from_toml(&written).unwrap();
    assert_eq!(reopened.recording.gif_fps, 10);
    assert_eq!(reopened.recording.mp4_fps, 28);

    // The pre-split `fps` key is gone for good: it is ignored instead of
    // being folded into either container.
    let old = Config::from_toml("[recording]\nfps = 20\n").unwrap();
    assert_eq!(old.recording, RecordingConfig::default());
}

#[test]
fn mp4_bitrate_is_optional_and_zero_is_automatic() {
    assert_eq!(RecordingConfig::default().mp4_bitrate_kbps, None);
    let missing = Config::from_toml("[recording]\ngif_fps = 20\n").unwrap();
    assert_eq!(missing.recording.mp4_bitrate_kbps, None);
    let zero = Config::from_toml("[recording]\nmp4_bitrate_kbps = 0\n").unwrap();
    assert_eq!(zero.recording.mp4_bitrate_kbps, Some(0));

    for kbps in [0, 1, 12_000, u32::MAX] {
        let mut config = Config::default();
        config.recording.mp4_bitrate_kbps = Some(kbps);
        let written = config.to_toml().unwrap();
        assert!(written.contains(&format!("mp4_bitrate_kbps = {kbps}")));
        let reopened = Config::from_toml(&written).unwrap();
        assert_eq!(reopened.recording.mp4_bitrate_kbps, Some(kbps));
    }

    let written = Config::default().to_toml().unwrap();
    assert!(!written.contains("mp4_bitrate_kbps"));
}

#[test]
fn watermark_defaults_select_no_target() {
    let config = Config::from_toml("[recording]\ngif_fps = 20\n").unwrap();
    assert_eq!(config.watermark, WatermarkConfig::default());
    assert_eq!(
        config
            .watermark
            .selected_template_id(WatermarkTarget::Screenshot),
        None
    );
    assert_eq!(
        config
            .watermark
            .selected_template_id(WatermarkTarget::Animation),
        None
    );
    assert_eq!(
        config
            .watermark
            .selected_template_id(WatermarkTarget::Video),
        None
    );
    assert!(
        WatermarkTarget::ALL
            .into_iter()
            .all(|target| !config.watermark.target_enabled(target))
    );
    assert_eq!(config.watermark.templates.len(), 1);
    assert!(
        config
            .watermark
            .templates
            .contains_key(WatermarkConfig::DEFAULT_TEMPLATE_ID)
    );
}

#[test]
fn watermark_application_targets_round_trip_independently() {
    let default_id = WatermarkConfig::DEFAULT_TEMPLATE_ID.to_string();
    for screenshots in [false, true] {
        for animations in [false, true] {
            for videos in [false, true] {
                let mut config = Config::default();
                let selections = [
                    (WatermarkTarget::Screenshot, screenshots),
                    (WatermarkTarget::Animation, animations),
                    (WatermarkTarget::Video, videos),
                ];
                for (target, selected) in selections {
                    let id = selected.then(|| default_id.clone());
                    config.watermark.select_template(target, id);
                }

                let reloaded = Config::from_toml(&config.to_toml().unwrap()).unwrap();
                assert_eq!(reloaded.watermark, config.watermark);
                for (target, selected) in selections {
                    assert_eq!(
                        reloaded.watermark.selected_template_id(target),
                        selected.then_some(default_id.as_str())
                    );
                    assert_eq!(reloaded.watermark.target_enabled(target), selected);
                }
                assert_eq!(
                    WatermarkTarget::ALL
                        .into_iter()
                        .any(|target| reloaded.watermark.target_enabled(target)),
                    screenshots || animations || videos
                );
            }
        }
    }
}

#[test]
fn watermark_templates_round_trip_and_unknown_preset_values_fall_back() {
    let config = Config::from_toml(
        "[watermark]\nscreenshots_template = \"brand\"\n\
         [watermark.templates.brand]\nname = \"Brand\"\n\
         [watermark.templates.brand.preset]\nplacement = \"top-center\"\n\
         margin_x = 12.5\nrotation_degrees = -15.0\nscale = 1.75\ntiled = true\n\
         [[watermark.templates.brand.preset.elements]]\nid = \"title\"\nkind = \"text\"\n\
         x = 10.0\ny = 20.0\nopacity = 0.5\n\
         [watermark.templates.brand.preset.elements.text]\ncontent = \"测试\"\n\
         font_size = 32.0\ncolor = \"#112233\"\n\
         [[watermark.templates.brand.preset.elements]]\nid = \"badge\"\nkind = \"image\"\n\
         x = 40.0\ny = 60.0\nopacity = 0.75\n\
         [watermark.templates.brand.preset.elements.image]\nsource = \"logo.png\"\nwidth = 96.0\n",
    )
    .unwrap();
    let preset = config
        .watermark
        .preset(WatermarkTarget::Screenshot)
        .unwrap();
    assert_eq!(preset.elements.len(), 2);
    assert_eq!(preset.elements[0].kind, WatermarkKind::Text);
    assert_eq!(preset.elements[0].text.content, "测试");
    assert_eq!(preset.elements[0].text.color, 0x11_22_33);
    assert_eq!(preset.elements[1].kind, WatermarkKind::Image);
    assert_eq!(preset.elements[1].image.source, "logo.png");
    assert_eq!(preset.elements[1].image.width, 96.0);
    assert_eq!(preset.placement, WatermarkPlacement::TopCenter);
    assert_eq!(preset.scale, 1.75);
    assert!(preset.tiled);
    assert_eq!(
        config
            .watermark
            .selected_template_id(WatermarkTarget::Screenshot),
        Some("brand")
    );
    assert_eq!(
        config
            .watermark
            .selected_template_id(WatermarkTarget::Animation),
        None
    );
    assert_eq!(
        config
            .watermark
            .selected_template_id(WatermarkTarget::Video),
        None
    );
    let reloaded = Config::from_toml(&config.to_toml().unwrap()).unwrap();
    assert_eq!(reloaded.watermark, config.watermark);

    let fallback = Config::from_toml(
        "[watermark.templates.brand.preset]\nplacement = \"diagonal\"\n\
         [[watermark.templates.brand.preset.elements]]\nkind = \"video\"\n\
         [watermark.templates.brand.preset.elements.text]\ncolor = \"nope\"\n",
    )
    .unwrap();
    let preset = fallback
        .watermark
        .templates
        .get("brand")
        .unwrap()
        .preset
        .clone();
    assert_eq!(preset.elements[0].kind, WatermarkKind::Text);
    assert_eq!(preset.placement, WatermarkPlacement::BottomRight);
    assert_eq!(
        preset.elements[0].text.color,
        TextWatermarkConfig::default().color
    );
}

#[test]
fn legacy_inline_watermark_preset_is_not_migrated() {
    let config = Config::from_toml(
        "[watermark]\nenabled = true\nkind = \"image\"\ncontent = \"Old\"\n\
         margin_x = 2.0\napply_to_videos = true\n",
    )
    .unwrap();
    assert_eq!(
        config
            .watermark
            .selected_template_id(WatermarkTarget::Screenshot),
        None
    );
    assert_eq!(
        config
            .watermark
            .selected_template_id(WatermarkTarget::Animation),
        None
    );
    assert_eq!(
        config
            .watermark
            .selected_template_id(WatermarkTarget::Video),
        None
    );
    assert!(
        WatermarkTarget::ALL
            .into_iter()
            .all(|target| !config.watermark.target_enabled(target))
    );
    assert_eq!(
        config.watermark.templates,
        WatermarkConfig::default().templates
    );
    assert!(
        config
            .watermark
            .preset(WatermarkTarget::Screenshot)
            .is_none()
    );
}

#[test]
fn watermark_template_non_finite_and_out_of_range_values_are_sanitized() {
    let mut config = Config::default();
    config.watermark.select_template(
        WatermarkTarget::Screenshot,
        Some(WatermarkConfig::DEFAULT_TEMPLATE_ID.into()),
    );
    let preset = &mut config
        .watermark
        .template_mut(WatermarkConfig::DEFAULT_TEMPLATE_ID)
        .unwrap()
        .preset;
    preset.margin_x = f32::NAN;
    preset.margin_y = f32::INFINITY;
    preset.rotation_degrees = f32::NEG_INFINITY;
    preset.scale = 100.0;
    preset.tile_spacing_x = -10.0;
    let mut second = WatermarkElement::new_image("el-1", "logo.png", f32::NAN);
    second.x = f32::INFINITY;
    second.y = -9999.0;
    second.opacity = -1.0;
    preset.elements[0].text.font_size = 1000.0;
    preset.elements[0].opacity = 4.0;
    preset.elements.push(second);
    config.sanitize();
    let preset = config
        .watermark
        .preset(WatermarkTarget::Screenshot)
        .unwrap();
    assert_eq!(preset.margin_x, WatermarkPreset::default().margin_x);
    assert_eq!(preset.margin_y, WatermarkPreset::default().margin_y);
    assert_eq!(preset.rotation_degrees, 0.0);
    assert_eq!(preset.scale, 8.0);
    assert_eq!(preset.tile_spacing_x, 8.0);
    assert_eq!(preset.elements[0].text.font_size, 256.0);
    assert_eq!(preset.elements[0].opacity, 1.0);
    assert_ne!(preset.elements[0].id, preset.elements[1].id);
    assert_eq!(preset.elements[1].image.width, 120.0);
    assert_eq!(preset.elements[1].x, 0.0);
    assert_eq!(preset.elements[1].y, -4096.0);
    assert_eq!(preset.elements[1].opacity, 0.0);
}

#[test]
fn watermark_templates_are_selected_independently_per_target() {
    let mut watermark = WatermarkConfig::default();

    let mut screenshot = WatermarkPreset::default();
    screenshot.elements[0].text.content = "Screenshot".into();
    let screenshot_id = watermark.save_template(None, "Screenshot".into(), screenshot);

    let mut animation = WatermarkPreset::default();
    animation.elements[0].text.content = "Animation".into();
    let animation_id = watermark.save_template(None, "Animation".into(), animation);

    let mut video = WatermarkPreset::default();
    video.elements[0].text.content = "Video".into();
    let video_id = watermark.save_template(None, "Video".into(), video);

    // Saving a template never selects it; the choice belongs to each output.
    assert!(
        WatermarkTarget::ALL
            .into_iter()
            .all(|target| !watermark.target_enabled(target))
    );
    assert_eq!(
        watermark.selected_template_id(WatermarkTarget::Screenshot),
        None
    );

    watermark.select_template(WatermarkTarget::Screenshot, Some(screenshot_id.clone()));
    watermark.select_template(WatermarkTarget::Animation, Some(animation_id.clone()));
    watermark.select_template(WatermarkTarget::Video, Some(video_id.clone()));

    assert_eq!(
        watermark.selected_template_id(WatermarkTarget::Screenshot),
        Some(screenshot_id.as_str())
    );
    assert_eq!(
        watermark.selected_template_id(WatermarkTarget::Animation),
        Some(animation_id.as_str())
    );
    assert_eq!(
        watermark.selected_template_id(WatermarkTarget::Video),
        Some(video_id.as_str())
    );
    assert!(
        WatermarkTarget::ALL
            .into_iter()
            .any(|target| watermark.target_enabled(target))
    );
    assert_eq!(
        watermark
            .preset(WatermarkTarget::Screenshot)
            .unwrap()
            .elements[0]
            .text
            .content,
        "Screenshot"
    );
    assert_eq!(
        watermark
            .preset(WatermarkTarget::Animation)
            .unwrap()
            .elements[0]
            .text
            .content,
        "Animation"
    );
    assert_eq!(
        watermark.preset(WatermarkTarget::Video).unwrap().elements[0]
            .text
            .content,
        "Video"
    );

    // Deselecting one output leaves the others untouched; there is no shared fallback.
    watermark.select_template(WatermarkTarget::Animation, None);
    assert!(!watermark.target_enabled(WatermarkTarget::Animation));
    assert!(watermark.preset(WatermarkTarget::Animation).is_none());
    assert_eq!(
        watermark
            .preset(WatermarkTarget::Screenshot)
            .unwrap()
            .elements[0]
            .text
            .content,
        "Screenshot"
    );
    assert_eq!(
        watermark.preset(WatermarkTarget::Video).unwrap().elements[0]
            .text
            .content,
        "Video"
    );
}

#[test]
fn watermark_rename_and_design_save_replace_preset() {
    let mut watermark = WatermarkConfig::default();
    let template = watermark
        .template_mut(WatermarkConfig::DEFAULT_TEMPLATE_ID)
        .unwrap();
    template.preset.placement = WatermarkPlacement::TopLeft;
    template.preset.margin_x = 40.0;
    template.preset.margin_y = 50.0;
    template.preset.tiled = true;
    template.preset.tile_spacing_x = 200.0;
    template.preset.tile_spacing_y = 140.0;

    assert!(watermark.rename_template(WatermarkConfig::DEFAULT_TEMPLATE_ID, "Primary".into()));
    assert!(!watermark.rename_template(WatermarkConfig::DEFAULT_TEMPLATE_ID, "  ".into()));

    let design = WatermarkPreset {
        elements: vec![
            WatermarkElement {
                x: 20.0,
                y: 30.0,
                ..WatermarkElement::new_text("el-1", "Line A")
            },
            WatermarkElement {
                x: 50.0,
                y: 70.0,
                ..WatermarkElement::new_text("el-2", "Line B")
            },
        ],
        rotation_degrees: 15.0,
        scale: 1.5,
        placement: WatermarkPlacement::Center,
        margin_x: 0.0,
        tiled: false,
        ..WatermarkPreset::default()
    };

    let saved_id = watermark.save_template_design(
        Some(WatermarkConfig::DEFAULT_TEMPLATE_ID.into()),
        "Ignored".into(),
        design,
    );
    assert_eq!(saved_id, WatermarkConfig::DEFAULT_TEMPLATE_ID);
    let updated = watermark
        .templates
        .get(WatermarkConfig::DEFAULT_TEMPLATE_ID)
        .unwrap();
    assert_eq!(updated.name, "Primary");
    assert_eq!(updated.preset.placement, WatermarkPlacement::Center);
    assert_eq!(updated.preset.margin_x, 0.0);
    assert_eq!(updated.preset.margin_y, 24.0);
    assert!(!updated.preset.tiled);
    assert_eq!(updated.preset.tile_spacing_x, 160.0);
    assert_eq!(updated.preset.tile_spacing_y, 96.0);
    assert_eq!(updated.preset.rotation_degrees, 15.0);
    assert_eq!(updated.preset.scale, 1.5);
    assert_eq!(updated.preset.elements[0].x, 0.0);
    assert_eq!(updated.preset.elements[0].y, 0.0);
    assert_eq!(updated.preset.elements[1].x, 30.0);
    assert_eq!(updated.preset.elements[1].y, 40.0);
    // Saving a design no longer selects it for any output.
    assert_eq!(
        watermark.selected_template_id(WatermarkTarget::Screenshot),
        None
    );
    assert!(
        WatermarkTarget::ALL
            .into_iter()
            .all(|target| !watermark.target_enabled(target))
    );
}

#[test]
fn watermark_template_names_are_unique_and_delete_clears_references() {
    let mut watermark = WatermarkConfig::default();
    assert!(watermark.template_name_exists(" snapIT ", None));
    assert!(!watermark.template_name_exists("snapIT", Some("default")));
    let id = watermark.save_template(None, "Brand".into(), WatermarkPreset::default());
    assert!(watermark.template_name_exists("brand", None));
    assert!(!watermark.template_name_exists("brand", Some(&id)));
    assert_eq!(watermark.unique_template_name("Brand"), "Brand 2");
    // Saving does not automatically select the template for an output.
    assert_eq!(
        watermark.selected_template_id(WatermarkTarget::Screenshot),
        None
    );
    assert!(!watermark.delete_template(WatermarkConfig::DEFAULT_TEMPLATE_ID));

    watermark.select_template(WatermarkTarget::Screenshot, Some(id.clone()));
    assert_eq!(
        watermark.selected_template_id(WatermarkTarget::Screenshot),
        Some(id.as_str())
    );
    assert!(watermark.delete_template(&id));
    assert!(!watermark.templates.contains_key(&id));
    assert_eq!(
        watermark.selected_template_id(WatermarkTarget::Screenshot),
        None
    );
    assert!(
        WatermarkTarget::ALL
            .into_iter()
            .all(|target| !watermark.target_enabled(target))
    );
}

#[test]
fn watermark_invalid_template_references_are_cleared_after_sanitize() {
    let mut watermark = WatermarkConfig {
        screenshots_template: Some("missing".into()),
        animations_template: Some("missing".into()),
        videos_template: Some("missing".into()),
        ..WatermarkConfig::default()
    };
    watermark.sanitize();
    for target in WatermarkTarget::ALL {
        assert_eq!(watermark.selected_template_id(target), None);
        assert!(!watermark.target_enabled(target));
    }
    assert!(
        WatermarkTarget::ALL
            .into_iter()
            .all(|target| !watermark.target_enabled(target))
    );
    assert!(
        watermark
            .templates
            .contains_key(WatermarkConfig::DEFAULT_TEMPLATE_ID)
    );
}

#[test]
fn watermark_styles_duplicate_and_usages_work_correctly() {
    let mut watermark = WatermarkConfig::default();
    let text = &mut watermark
        .template_mut(WatermarkConfig::DEFAULT_TEMPLATE_ID)
        .unwrap()
        .preset
        .elements[0]
        .text;
    text.bold = true;
    text.shadow = true;
    text.stroke_width = 2.5;
    text.stroke_color = 0x11_22_33;
    text.background = true;
    text.background_color = 0x44_55_66;
    text.background_opacity = 0.8;

    let mut img = WatermarkElement::new_image("el-2", "badge.png", 64.0);
    img.image.corner_radius = 50.0;
    watermark
        .template_mut(WatermarkConfig::DEFAULT_TEMPLATE_ID)
        .unwrap()
        .preset
        .elements
        .push(img);

    // Which outputs use a template is now an explicit per-target selection.
    for target in WatermarkTarget::ALL {
        watermark.select_template(target, Some(WatermarkConfig::DEFAULT_TEMPLATE_ID.into()));
    }
    let default_id = WatermarkConfig::DEFAULT_TEMPLATE_ID;
    let usages = |config: &WatermarkConfig, id: &str| -> Vec<WatermarkTarget> {
        WatermarkTarget::ALL
            .into_iter()
            .filter(|target| config.selected_template_id(*target) == Some(id))
            .collect()
    };

    let config = Config {
        watermark: watermark.clone(),
        ..Config::default()
    };
    let round_tripped = Config::from_toml(&config.to_toml().unwrap()).unwrap();
    let loaded = round_tripped
        .watermark
        .preset(WatermarkTarget::Screenshot)
        .unwrap();
    assert!(loaded.elements[0].text.bold);
    assert!(loaded.elements[0].text.shadow);
    assert_eq!(loaded.elements[0].text.stroke_width, 2.5);
    assert_eq!(loaded.elements[0].text.stroke_color, 0x11_22_33);
    assert!(loaded.elements[0].text.background);
    assert_eq!(loaded.elements[0].text.background_color, 0x44_55_66);
    assert_eq!(loaded.elements[0].text.background_opacity, 0.8);
    assert_eq!(loaded.elements[1].image.corner_radius, 50.0);

    let mut bad = config.watermark.clone();
    let bad_el = &mut bad
        .template_mut(WatermarkConfig::DEFAULT_TEMPLATE_ID)
        .unwrap()
        .preset
        .elements[0];
    bad_el.text.stroke_width = 999.0;
    bad_el.text.background_opacity = f32::NAN;
    bad_el.text.stroke_color = hex_color::INVALID;
    bad_el.text.background_color = hex_color::INVALID;
    bad.template_mut(WatermarkConfig::DEFAULT_TEMPLATE_ID)
        .unwrap()
        .preset
        .elements[1]
        .image
        .corner_radius = 200.0;
    bad.sanitize();
    let sanitized = bad.preset(WatermarkTarget::Screenshot).unwrap();
    assert_eq!(sanitized.elements[0].text.stroke_width, 12.0);
    assert_eq!(sanitized.elements[0].text.background_opacity, 0.55);
    assert_eq!(
        sanitized.elements[0].text.stroke_color,
        TextWatermarkConfig::default().stroke_color
    );
    assert_eq!(
        sanitized.elements[0].text.background_color,
        TextWatermarkConfig::default().background_color
    );
    assert_eq!(sanitized.elements[1].image.corner_radius, 50.0);

    assert_eq!(
        usages(&watermark, default_id),
        WatermarkTarget::ALL.to_vec()
    );

    // Deselect one output, then duplicate: the copy is not selected anywhere.
    watermark.select_template(WatermarkTarget::Video, None);
    let dup_id = watermark
        .duplicate_template(WatermarkConfig::DEFAULT_TEMPLATE_ID)
        .unwrap();
    assert_eq!(watermark.templates.get(&dup_id).unwrap().name, "SnapIt 2");
    assert_eq!(
        usages(&watermark, default_id),
        vec![WatermarkTarget::Screenshot, WatermarkTarget::Animation]
    );
    assert_eq!(usages(&watermark, &dup_id), Vec::<WatermarkTarget>::new());
    watermark.select_template(WatermarkTarget::Video, Some(dup_id.clone()));
    assert_eq!(usages(&watermark, &dup_id), vec![WatermarkTarget::Video]);
}

#[test]
fn hotkey_defaults_ignore_legacy_scroll_config_and_round_trip() {
    let legacy = Config::from_toml(
        "[hotkeys]\ngif = \"Alt+Shift+G\"\n[scroll]\nauto_scroll_speed = \"fast\"\nshow_preview = false\n",
    )
    .unwrap();
    assert_eq!(legacy.hotkeys.scroll, Hotkeys::default().scroll);

    let mut config = Config::from_toml("[hotkeys]\nscroll = \"Ctrl+Alt+S\"\n").unwrap();
    config.sanitize();

    let reloaded = Config::from_toml(&config.to_toml().unwrap()).unwrap();
    assert_eq!(reloaded.hotkeys.scroll, "Ctrl+Alt+S");
}

#[test]
fn watermark_name_dedup_and_rename_respect_64_char_limit() {
    let mut watermark = WatermarkConfig::default();
    let long_a = format!("{}A", "x".repeat(64));
    let long_b = format!("{}B", "x".repeat(64));
    let id_a = watermark.save_template(None, long_a.clone(), WatermarkPreset::default());
    assert_eq!(
        watermark.templates.get(&id_a).unwrap().name.chars().count(),
        WatermarkTemplate::MAX_NAME_CHARS
    );
    // Second name sharing the 64-char prefix must be recognized as duplicate.
    assert!(watermark.template_name_exists(&long_b, None));
    let id_b = watermark.save_template(None, "Other".into(), WatermarkPreset::default());
    assert!(!watermark.rename_template(&id_b, long_b));

    // Generating a unique name from a full-length 64-char name stays within 64 chars
    // and remains distinct after sanitize().
    let generated = watermark.unique_template_name(&long_a);
    assert!(generated.chars().count() <= WatermarkTemplate::MAX_NAME_CHARS);
    assert_ne!(generated, watermark.templates.get(&id_a).unwrap().name);
    assert!(!watermark.template_name_exists(&generated, None));
}

#[test]
fn watermark_next_duplicate_name_avoids_repeated_suffixes() {
    let mut watermark = WatermarkConfig::default();
    let first_dup = watermark.next_duplicate_name("SnapIt");
    assert_eq!(first_dup, "SnapIt 2");
    let id2 = watermark.save_template(None, first_dup, WatermarkPreset::default());
    assert_eq!(watermark.next_duplicate_name("SnapIt 2"), "SnapIt 3");
    // Unsaved draft with an existing stem also increments cleanly instead of appending "2".
    watermark.delete_template(&id2);
    assert_eq!(watermark.next_duplicate_name("SnapIt 2"), "SnapIt 3");
    // Unsaved draft without an existing stem still avoids colliding with itself.
    assert_eq!(watermark.next_duplicate_name("Draft"), "Draft 2");
    // Trailing year numbers remain part of the base when no matching stem exists.
    assert_eq!(watermark.next_duplicate_name("Brand 2026"), "Brand 2026 2");
}

#[test]
fn annotation_toolbar_order_and_visibility_roundtrip_and_sanitize() {
    let mut config = Config::default();
    assert!(config.annotations.is_toolbar_default());
    assert!(config.annotations.move_tool(AnnotationTool::Arrow, -1));
    assert_eq!(config.annotations.toolbar_order[0], AnnotationTool::Arrow);
    assert_eq!(config.annotations.toolbar_order[1], AnnotationTool::Rect);

    config.annotations.set_tool_visible(AnnotationTool::Line, false);
    config.annotations.set_tool_visible(AnnotationTool::Step, false);
    assert!(!config.annotations.is_toolbar_default());
    assert_eq!(
        config.annotations.toolbar_overflow_tools(),
        vec![AnnotationTool::Line, AnnotationTool::Step]
    );
    assert!(!config
        .annotations
        .toolbar_visible_tools()
        .contains(&AnnotationTool::Line));

    let encoded = toml::to_string_pretty(&config).unwrap();
    let decoded: Config = toml::from_str(&encoded).unwrap();
    assert_eq!(decoded.annotations.toolbar_order, config.annotations.toolbar_order);
    assert_eq!(decoded.annotations.toolbar_hidden, config.annotations.toolbar_hidden);

    let dirty: Config = toml::from_str(
        r#"
[annotations]
toolbar_order = ["step", "unknown_tool", "step", "arrow"]
toolbar_hidden = ["mosaic", "bad_tool", "mosaic"]
"#,
    )
    .unwrap();
    assert_eq!(dirty.annotations.toolbar_order.len(), AnnotationTool::ALL.len());
    assert_eq!(dirty.annotations.toolbar_order[0], AnnotationTool::Step);
    assert_eq!(dirty.annotations.toolbar_order[1], AnnotationTool::Arrow);
    assert_eq!(dirty.annotations.toolbar_hidden, vec![AnnotationTool::Mosaic]);

    let mut reset = decoded;
    reset.annotations.reset_toolbar();
    assert!(reset.annotations.is_toolbar_default());
}

#[test]
fn apply_style_defaults_preserves_toolbar_layout_and_handles_boundaries() {
    let mut current = AnnotationConfig::default();
    assert!(!current.move_tool(AnnotationTool::Rect, -1));
    assert!(!current.move_tool(AnnotationTool::Step, 1));
    assert!(current.move_tool(AnnotationTool::Text, -2));
    for tool in AnnotationTool::ALL {
        current.set_tool_visible(tool, false);
    }
    assert!(current.toolbar_visible_tools().is_empty());
    assert_eq!(current.toolbar_overflow_tools().len(), AnnotationTool::ALL.len());

    let expected_order = current.toolbar_order.clone();
    let expected_hidden = current.toolbar_hidden.clone();

    let mut updated_styles = AnnotationConfig {
        arrow_style: ArrowStyle::Double,
        arrow_path: ArrowPath::Polyline,
        ..AnnotationConfig::default()
    };
    updated_styles.rect.size = 10;

    current.apply_style_defaults(&updated_styles);
    assert_eq!(current.arrow_style, ArrowStyle::Double);
    assert_eq!(current.arrow_path, ArrowPath::Polyline);
    assert_eq!(current.rect.size, 10);
    assert_eq!(current.toolbar_order, expected_order);
    assert_eq!(current.toolbar_hidden, expected_hidden);
}
