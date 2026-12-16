mod watermark;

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
fn pin_shadow_and_ocr_auto_open_text_panel_round_trip() {
    let defaults = Config::default();
    assert!(defaults.capture.pin_shadow);
    assert!(!defaults.ocr.auto_open_text_panel);

    let fallback = Config::from_toml("[capture]\n[ocr]\n").unwrap();
    assert!(fallback.capture.pin_shadow);
    assert!(!fallback.ocr.auto_open_text_panel);

    let mut config = Config::from_toml(
        "[capture]\npin_shadow = false\n[ocr]\nauto_open_text_panel = true\n",
    )
    .unwrap();
    assert!(!config.capture.pin_shadow);
    assert!(config.ocr.auto_open_text_panel);

    let written = config.to_toml().unwrap();
    let reopened = Config::from_toml(&written).unwrap();
    assert!(!reopened.capture.pin_shadow);
    assert!(reopened.ocr.auto_open_text_panel);

    config.capture.pin_shadow = true;
    config.ocr.auto_open_text_panel = false;
    let written = config.to_toml().unwrap();
    let reopened = Config::from_toml(&written).unwrap();
    assert!(reopened.capture.pin_shadow);
    assert!(!reopened.ocr.auto_open_text_panel);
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
    assert_eq!(AnnotationTool::ALL.len(), 9);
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
fn line_style_round_trips_and_falls_back_on_unknown() {
    for style in LineStyle::ALL {
        let mut config = Config::default();
        config.annotations.line_style = style;
        let written = config.to_toml().unwrap();
        let reopened = Config::from_toml(&written).unwrap();
        assert_eq!(reopened.annotations.line_style, style);
    }
    assert_eq!(LineStyle::parse("dash_dot"), Some(LineStyle::DashDot));
    assert_eq!(LineStyle::parse("bar-ends"), Some(LineStyle::BarEnds));
    let unknown = Config::from_toml("[annotations]\nline_style = \"zigzag\"\n").unwrap();
    assert_eq!(unknown.annotations.line_style, LineStyle::Solid);

    for style in RectStyle::ALL {
        let mut config = Config::default();
        config.annotations.rect_style = style;
        let written = config.to_toml().unwrap();
        let reopened = Config::from_toml(&written).unwrap();
        assert_eq!(reopened.annotations.rect_style, style);
    }
    let unknown_rect = Config::from_toml("[annotations]\nrect_style = \"star\"\n").unwrap();
    assert_eq!(unknown_rect.annotations.rect_style, RectStyle::Outline);

    for style in PenStyle::ALL {
        let mut config = Config::default();
        config.annotations.pen_style = style;
        let written = config.to_toml().unwrap();
        let reopened = Config::from_toml(&written).unwrap();
        assert_eq!(reopened.annotations.pen_style, style);
    }
    let unknown_pen = Config::from_toml("[annotations]\npen_style = \"spray\"\n").unwrap();
    assert_eq!(unknown_pen.annotations.pen_style, PenStyle::Normal);

    for style in MosaicStyle::ALL {
        let mut config = Config::default();
        config.annotations.mosaic_style = style;
        let written = config.to_toml().unwrap();
        let reopened = Config::from_toml(&written).unwrap();
        assert_eq!(reopened.annotations.mosaic_style, style);
    }
    let unknown_mosaic = Config::from_toml("[annotations]\nmosaic_style = \"swirl\"\n").unwrap();
    assert_eq!(
        unknown_mosaic.annotations.mosaic_style,
        MosaicStyle::PixelRect
    );

    for style in TextStyle::ALL {
        let mut config = Config::default();
        config.annotations.text_style = style;
        let written = config.to_toml().unwrap();
        let reopened = Config::from_toml(&written).unwrap();
        assert_eq!(reopened.annotations.text_style, style);
    }
    let unknown_text = Config::from_toml("[annotations]\ntext_style = \"neon\"\n").unwrap();
    assert_eq!(unknown_text.annotations.text_style, TextStyle::Plain);

    for font in TextFont::ALL {
        let mut config = Config::default();
        config.annotations.text_font = font;
        let written = config.to_toml().unwrap();
        let reopened = Config::from_toml(&written).unwrap();
        assert_eq!(reopened.annotations.text_font, font);
    }
    let unknown_font = Config::from_toml("[annotations]\ntext_font = \"comic_magic\"\n").unwrap();
    assert_eq!(unknown_font.annotations.text_font, TextFont::System);

    for style in StepStyle::ALL {
        let mut config = Config::default();
        config.annotations.step_style = style;
        let written = config.to_toml().unwrap();
        let reopened = Config::from_toml(&written).unwrap();
        assert_eq!(reopened.annotations.step_style, style);
    }
    let unknown_step = Config::from_toml("[annotations]\nstep_style = \"roman\"\n").unwrap();
    assert_eq!(unknown_step.annotations.step_style, StepStyle::Number);

    for style in SpotlightStyle::ALL {
        let mut config = Config::default();
        config.annotations.spotlight_style = style;
        let written = config.to_toml().unwrap();
        let reopened = Config::from_toml(&written).unwrap();
        assert_eq!(reopened.annotations.spotlight_style, style);
    }
    let unknown_spotlight =
        Config::from_toml("[annotations]\nspotlight_style = \"diamond\"\n").unwrap();
    assert_eq!(
        unknown_spotlight.annotations.spotlight_style,
        SpotlightStyle::Rect
    );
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
    assert!(!current.move_tool(*AnnotationTool::ALL.last().unwrap(), 1));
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
        line_style: LineStyle::Wavy,
        ..AnnotationConfig::default()
    };
    updated_styles.rect.size = 10;

    current.apply_style_defaults(&updated_styles);
    assert_eq!(current.arrow_style, ArrowStyle::Double);
    assert_eq!(current.arrow_path, ArrowPath::Polyline);
    assert_eq!(current.line_style, LineStyle::Wavy);
    assert_eq!(current.rect.size, 10);
    assert_eq!(current.toolbar_order, expected_order);
    assert_eq!(current.toolbar_hidden, expected_hidden);
}

#[test]
fn arrow_path_toggle_alternates_between_curve_and_polyline() {
    assert_eq!(ArrowPath::Curve.toggle(), ArrowPath::Polyline);
    assert_eq!(ArrowPath::Polyline.toggle(), ArrowPath::Curve);
}

#[test]
fn ocr_engine_defaults_round_trips_and_sanitizes() {
    assert_eq!(OcrConfig::default().engine, "auto");
    let legacy = Config::from_toml("[ocr]\nlanguage = \"zh-Hans\"\n").unwrap();
    assert_eq!(legacy.ocr.engine, "auto");
    assert_eq!(legacy.ocr.language, "zh-Hans");

    for engine in ["auto", "system", "rapidocr"] {
        let mut config = Config::default();
        config.ocr.engine = engine.into();
        let written = config.to_toml().unwrap();
        let reopened = Config::from_toml(&written).unwrap();
        assert_eq!(reopened.ocr.engine, engine);
    }

    let invalid = Config::from_toml("[ocr]\nengine = \"tesseract\"\n").unwrap();
    assert_eq!(invalid.ocr.engine, "auto");
}

#[test]
fn webp_image_format_and_color_format_round_trip() {
    assert_eq!(ImageFormat::parse("WEBP"), Some(ImageFormat::Webp));
    assert_eq!(ImageFormat::Webp.extension(), "webp");
    assert_eq!(
        ImageFormat::from_path(Path::new("/tmp/shot.webp")),
        Some(ImageFormat::Webp)
    );

    assert_eq!(ColorFormat::Hex.next(), ColorFormat::Rgb);
    assert_eq!(ColorFormat::Rgb.next(), ColorFormat::Hsl);
    assert_eq!(ColorFormat::Hsl.next(), ColorFormat::Oklch);
    assert_eq!(ColorFormat::Oklch.next(), ColorFormat::Hex);
    assert_eq!(ColorFormat::parse("OKLCH"), Some(ColorFormat::Oklch));

    assert_eq!(ColorFormat::Hex.format_rgb(0xFF8000), "#FF8000");
    assert_eq!(ColorFormat::Rgb.format_rgb(0xFF8000), "rgb(255, 128, 0)");
    assert_eq!(ColorFormat::Hsl.format_rgb(0xFF0000), "hsl(0, 100%, 50%)");
    assert_eq!(ColorFormat::Hsl.format_rgb(0x808080), "hsl(0, 0%, 50%)");
    assert_eq!(ColorFormat::Oklch.format_rgb(0x000000), "oklch(0.0% 0 0)");
    assert_eq!(ColorFormat::Oklch.format_rgb(0xFFFFFF), "oklch(100.0% 0 0)");
    let red_oklch = ColorFormat::Oklch.format_rgb(0xFF0000);
    assert!(red_oklch.starts_with("oklch(62.8% "), "{red_oklch}");

    assert_eq!(ColorFormat::Hex.format_compact_rgb(0xFF8000), "#FF8000");
    assert_eq!(ColorFormat::Rgb.format_compact_rgb(0xFF8000), "255, 128, 0");
    assert_eq!(ColorFormat::Hsl.format_compact_rgb(0xFF0000), "0, 100%, 50%");
    assert_eq!(ColorFormat::Oklch.format_compact_rgb(0xFFFFFF), "100.0% 0 0");
    assert!(
        ColorFormat::Oklch
            .format_compact_rgb(0xFF0000)
            .starts_with("62.8% ")
    );

    let mut config = Config::default();
    config.capture.image_format = ImageFormat::Webp;
    config.capture.color_format = ColorFormat::Oklch;
    let written = config.to_toml().unwrap();
    let reopened = Config::from_toml(&written).unwrap();
    assert_eq!(reopened.capture.image_format, ImageFormat::Webp);
    assert_eq!(reopened.capture.color_format, ColorFormat::Oklch);
}
