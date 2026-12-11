use super::*;
use crate::Config;

#[test]
fn toolbar_config_supports_custom_groups_more_position_visibility_and_roundtrip() {
    let mut config = Config::default();
    assert!(config.capture.toolbar.is_default());

    let copy_ix = config
        .capture
        .toolbar
        .slots
        .iter()
        .position(|slot| *slot == ToolbarSlot::Item(ToolbarItem::Copy))
        .unwrap();
    let new_ix = config.capture.toolbar.move_slot(copy_ix, -1).unwrap();
    assert_eq!(new_ix, copy_ix - 1);

    let div_ix = config.capture.toolbar.insert_divider_after(0).unwrap();
    assert_eq!(config.capture.toolbar.slots[div_ix], ToolbarSlot::Divider);
    assert!(config.capture.toolbar.insert_divider_after(0).is_none());
    assert!(config.capture.toolbar.remove_divider_at(div_ix));

    let scroll_ix = config
        .capture
        .toolbar
        .slots
        .iter()
        .position(|slot| *slot == ToolbarSlot::Item(ToolbarItem::Scroll))
        .unwrap();
    assert!(config.capture.toolbar.hide_item_at(scroll_ix));
    assert!(config.capture.toolbar.hidden.contains(&ToolbarItem::Scroll));

    config.capture.toolbar.set_show_more(true);
    assert!(config.capture.toolbar.show_more);
    assert!(!config.capture.toolbar.is_default());

    let encoded = config.to_toml().unwrap();
    let decoded = Config::from_toml(&encoded).unwrap();
    assert_eq!(decoded.capture.toolbar, config.capture.toolbar);

    config
        .capture
        .toolbar
        .sync_annotation_toolbar(&mut config.annotations);
    assert_eq!(
        config.annotations.toolbar_order.len(),
        AnnotationTool::ALL.len()
    );

    assert!(config.capture.toolbar.show_item(ToolbarItem::Scroll).is_some());
    assert!(!config.capture.toolbar.hidden.contains(&ToolbarItem::Scroll));

    config.capture.toolbar.reset();
    assert!(config.capture.toolbar.is_default());
}

#[test]
fn toolbar_config_dnd_methods_handle_reordering_showing_hiding_and_dividers() {
    let mut tb = ToolbarConfig::default();

    // move_slot_to: moving left, moving right, moving to end, no-op on self
    let copy_ix = tb
        .slots
        .iter()
        .position(|slot| *slot == ToolbarSlot::Item(ToolbarItem::Copy))
        .unwrap();
    assert!(!tb.move_slot_to(copy_ix, copy_ix));
    assert!(!tb.move_slot_to(copy_ix, copy_ix + 1));
    assert!(tb.move_slot_to(copy_ix, 0));
    assert_eq!(tb.slots[0], ToolbarSlot::Item(ToolbarItem::Copy));
    let len = tb.slots.len();
    assert!(tb.move_slot_to(0, len));
    assert_eq!(tb.slots.last(), Some(&ToolbarSlot::Item(ToolbarItem::Copy)));

    // move_slot_to cleans up adjacent dividers via sanitize
    assert!(tb.insert_divider_at(1));
    assert_eq!(tb.slots[1], ToolbarSlot::Divider);
    assert!(!tb.insert_divider_at(0));
    assert!(!tb.insert_divider_at(1));
    assert!(!tb.insert_divider_at(2));
    assert!(!tb.insert_divider_at(tb.slots.len()));

    // hide_item_at_pool_pos and move_hidden_item
    assert!(tb.hide_item_at_pool_pos(0, None));
    let first_hidden = tb.hidden[0];
    let second_ix = tb
        .slots
        .iter()
        .position(|slot| matches!(slot, ToolbarSlot::Item(_)))
        .unwrap();
    assert!(tb.hide_item_at_pool_pos(second_ix, Some(0)));
    assert_eq!(tb.hidden.len(), 2);
    let top_hidden = tb.hidden[0];
    assert_ne!(top_hidden, first_hidden);
    assert!(tb.move_hidden_item(top_hidden, 2));
    assert_eq!(tb.hidden, vec![first_hidden, top_hidden]);
    assert!(!tb.move_hidden_item(ToolbarItem::Copy, 0));

    // show_item_at
    assert!(tb.show_item_at(top_hidden, 0));
    assert_eq!(tb.slots[0], ToolbarSlot::Item(top_hidden));
    assert!(!tb.show_item_at(top_hidden, 0));

    // show_more_at
    tb.set_show_more(false);
    assert!(tb.show_more_at(1));
    assert!(tb.show_more);
    assert_eq!(tb.slots[1], ToolbarSlot::More);
    let end = tb.slots.len();
    assert!(tb.show_more_at(end));
    assert_eq!(tb.slots.last(), Some(&ToolbarSlot::More));

    // Refuse hiding the last visible item
    while tb.visible_item_count() > 1 {
        let ix = tb
            .slots
            .iter()
            .position(|slot| matches!(slot, ToolbarSlot::Item(_)))
            .unwrap();
        assert!(tb.hide_item_at_pool_pos(ix, None));
    }
    let last_ix = tb
        .slots
        .iter()
        .position(|slot| matches!(slot, ToolbarSlot::Item(_)))
        .unwrap();
    assert!(!tb.hide_item_at_pool_pos(last_ix, None));
}

#[test]
fn newly_added_annotation_tools_join_annotation_group_in_existing_configs() {
    let old_toml = r#"
[capture.toolbar]
slots = ["rect", "arrow", "line", "pen", "mosaic", "text", "step", "more", "divider", "undo", "clear", "divider", "scroll", "record_animation", "record_video", "edit", "divider", "ocr", "pin", "save", "cancel", "copy"]
"#;
    let config = Config::from_toml(old_toml).unwrap();
    let slots = &config.capture.toolbar.slots;
    let step_ix = slots
        .iter()
        .position(|s| *s == ToolbarSlot::Item(ToolbarItem::Step))
        .unwrap();
    let more_ix = slots
        .iter()
        .position(|s| *s == ToolbarSlot::More)
        .unwrap();
    assert_eq!(slots[step_ix + 1], ToolbarSlot::Item(ToolbarItem::Spotlight));
    assert_eq!(slots[step_ix + 2], ToolbarSlot::Item(ToolbarItem::Loupe));
    assert!(step_ix + 2 < more_ix);
}

#[test]
fn scroll_only_buttons_migrate_after_scroll_and_respect_visibility_and_order() {
    assert!(!ToolbarItem::Scroll.is_scroll_only());
    assert!(ToolbarItem::ScrollAutoUp.is_scroll_only());
    assert!(ToolbarItem::ScrollAutoDown.is_scroll_only());
    assert!(ToolbarItem::ScrollPreviewToggle.is_scroll_only());
    assert!(ToolbarItem::ScrollReset.is_scroll_only());

    let old_toml = r#"
[capture.toolbar]
slots = ["rect", "arrow", "line", "pen", "mosaic", "text", "step", "spotlight", "loupe", "more", "divider", "undo", "clear", "divider", "scroll", "record_animation", "record_video", "edit", "divider", "ocr", "pin", "save", "cancel", "copy"]
"#;
    let mut config = Config::from_toml(old_toml).unwrap();
    let slots = &config.capture.toolbar.slots;
    let scroll_ix = slots
        .iter()
        .position(|s| *s == ToolbarSlot::Item(ToolbarItem::Scroll))
        .unwrap();
    assert_eq!(
        slots[scroll_ix + 1],
        ToolbarSlot::Item(ToolbarItem::ScrollAutoUp)
    );
    assert_eq!(
        slots[scroll_ix + 2],
        ToolbarSlot::Item(ToolbarItem::ScrollAutoDown)
    );
    assert_eq!(
        slots[scroll_ix + 3],
        ToolbarSlot::Item(ToolbarItem::ScrollPreviewToggle)
    );
    assert_eq!(
        slots[scroll_ix + 4],
        ToolbarSlot::Item(ToolbarItem::ScrollReset)
    );
    assert_eq!(
        config.capture.toolbar.visible_scroll_control_items(),
        vec![
            ToolbarItem::ScrollAutoUp,
            ToolbarItem::ScrollAutoDown,
            ToolbarItem::ScrollPreviewToggle,
            ToolbarItem::ScrollReset,
        ]
    );

    assert!(config.capture.toolbar.move_slot_to(scroll_ix + 4, scroll_ix + 1));
    assert_eq!(
        config.capture.toolbar.visible_scroll_control_items(),
        vec![
            ToolbarItem::ScrollReset,
            ToolbarItem::ScrollAutoUp,
            ToolbarItem::ScrollAutoDown,
            ToolbarItem::ScrollPreviewToggle,
        ]
    );

    let down_ix = config
        .capture
        .toolbar
        .slots
        .iter()
        .position(|s| *s == ToolbarSlot::Item(ToolbarItem::ScrollAutoDown))
        .unwrap();
    assert!(config.capture.toolbar.hide_item_at(down_ix));
    assert_eq!(
        config.capture.toolbar.visible_scroll_control_items(),
        vec![
            ToolbarItem::ScrollReset,
            ToolbarItem::ScrollAutoUp,
            ToolbarItem::ScrollPreviewToggle,
        ]
    );
}
