use super::*;

#[test]
fn every_tool_leaves_a_mark_in_the_export() {
    let mut image = RgbaImage::from_fn(960, 640, |x, y| {
        let wave = ((x as f32 / 37.0).sin() * 26.0 + (y as f32 / 23.0).cos() * 18.0) as i32;
        let grain = ((x * 7 + y * 13) % 41) as i32 - 20;
        Rgba([
            (70 + wave + grain).clamp(0, 255) as u8,
            (120 + wave / 2 + grain).clamp(0, 255) as u8,
            (190 - wave + grain).clamp(0, 255) as u8,
            255,
        ])
    });
    let before = image.clone();
    let mut layer = Layer::default();

    layer.set_tool(Tool::Rect);
    layer.set_color(0xFF3B30);
    rect(&mut layer, (60.0, 70.0), (300.0, 200.0));

    layer.set_tool(Tool::Arrow);
    layer.set_color(0x34C759);
    rect(&mut layer, (520.0, 90.0), (860.0, 190.0));

    layer.set_tool(Tool::Line);
    layer.set_color(0xFFCC00);
    layer.set_size(6.0);
    rect(&mut layer, (520.0, 230.0), (860.0, 300.0));

    layer.set_tool(Tool::Pen);
    layer.set_color(0xAF52DE);
    layer.set_size(4.0);
    layer.pointer_down(60.0, 300.0);
    for step in 0..240 {
        let t = step as f32 / 10.0;
        layer.pointer_move(60.0 + step as f32 * 1.6, 380.0 + t.sin() * 40.0);
    }
    layer.pointer_up();

    layer.set_tool(Tool::Mosaic);
    layer.set_size(14.0);
    rect(&mut layer, (60.0, 480.0), (420.0, 600.0));

    layer.set_tool(Tool::Step);
    layer.set_color(0xFF9500);
    layer.set_size(18.0);
    layer.pointer_down(470.0, 470.0);
    layer.pointer_up();
    layer.pointer_down(540.0, 470.0);
    layer.pointer_up();

    layer.set_tool(Tool::Text);
    layer.set_color(0xFFFFFF);
    layer.set_size(28.0);
    layer.pointer_down(600.0, 500.0);
    layer.insert_text("SnapIt 标注 1");
    layer.commit();

    bake(&mut image, layer.committed(), 1.0);
    assert_eq!(layer.committed().len(), 8);
    let changed = image
        .pixels()
        .zip(before.pixels())
        .filter(|(after, was)| after != was)
        .count();
    assert!(
        changed > 4000,
        "each tool must paint something, got {changed}"
    );
}

#[test]
fn the_last_drawn_shape_stays_picked() {
    let mut layer = Layer::default();
    rect(&mut layer, (4.0, 4.0), (20.0, 20.0));
    assert_eq!(layer.selected(), Some(0));
    rect(&mut layer, (60.0, 60.0), (80.0, 80.0));
    assert_eq!(layer.selected(), Some(1));

    // The style controls now restyle the shape just drawn.
    layer.set_size(12.0);
    assert_eq!(layer.committed()[1].style().size, 12.0);
    assert_eq!(layer.committed()[0].style(), Style::default());
    assert_eq!(layer.config().rect, AnnotationTool::Rect.default_style());

    // Starting the next shape drops the pick, so its own drag is clean.
    layer.pointer_down(200.0, 200.0);
    assert_eq!(layer.selected(), None);
}

#[test]
fn a_stamp_and_finished_text_stay_picked_too() {
    let mut layer = Layer::default();
    layer.set_tool(Tool::Step);
    layer.pointer_down(30.0, 30.0);
    assert_eq!(layer.selected(), Some(0));

    let mut layer = Layer::default();
    layer.set_tool(Tool::Text);
    layer.pointer_down(20.0, 20.0);
    layer.insert_text("hi");
    layer.commit();
    assert_eq!(layer.selected(), Some(0));
    assert_eq!(layer.committed().len(), 1);
}

#[test]
fn picking_is_independent_of_the_armed_tool() {
    let mut layer = Layer::default();
    rect(&mut layer, (4.0, 4.0), (40.0, 40.0));
    assert_eq!(layer.selected(), Some(0));
    // The rectangle tool is still armed, so the handles can be grabbed.
    assert_eq!(layer.tool(), Tool::Rect);
    assert!(layer.shows_pick());
    assert!(!layer.selected_handles().is_empty());

    assert!(layer.deselect());
    assert!(!layer.shows_pick());
    assert!(!layer.deselect());

    // Empty canvas is reported without changing the pick.
    assert!(!layer.hits_at(300.0, 300.0));
    assert!(layer.hits_at(4.0, 20.0));
    assert!(layer.shows_pick() == layer.selected().is_some());
}

#[test]
fn empty_canvas_press_drops_the_pick_and_starts_a_shape() {
    let mut layer = Layer::default();
    rect(&mut layer, (4.0, 4.0), (40.0, 40.0));
    assert_eq!(layer.selected(), Some(0));
    layer.pointer_down(200.0, 200.0);
    assert_eq!(layer.selected(), None);
    assert!(layer.is_dragging());
}

#[test]
fn restyling_a_picked_shape_leaves_the_others_alone() {
    let mut layer = Layer::default();
    rect(&mut layer, (4.0, 4.0), (20.0, 20.0));
    rect(&mut layer, (60.0, 60.0), (80.0, 80.0));
    assert_eq!(layer.committed().len(), 2);

    assert!(layer.select_at(5.0, 5.0));
    assert_eq!(layer.selected(), Some(0));
    layer.set_color(0x3B82F6);
    layer.set_size(12.0);

    assert_eq!(layer.committed()[0].style().color, 0x3B82F6);
    assert_eq!(layer.committed()[0].style().size, 12.0);
    assert_eq!(layer.committed()[1].style(), Style::default());
    assert_eq!(layer.config().rect, AnnotationTool::Rect.default_style());

    assert!(layer.delete_selected());
    assert_eq!(layer.committed().len(), 1);
    assert_eq!(layer.selected(), None);
}

#[test]
fn a_restyle_is_one_undo_step() {
    let mut layer = Layer::default();
    rect(&mut layer, (4.0, 4.0), (20.0, 20.0));
    let original = layer.committed()[0].style();
    assert_eq!(layer.selected(), Some(0));

    // A slider drag arrives as one change per tick, then a palette click.
    for size in 5..=18 {
        layer.set_size(size as f32);
    }
    layer.set_color(0x3B82F6);
    assert_eq!(layer.committed()[0].style().size, 18.0);
    assert_eq!(layer.committed()[0].style().color, 0x3B82F6);

    layer.undo();
    assert_eq!(layer.committed().len(), 1, "the shape must survive undo");
    assert_eq!(layer.committed()[0].style(), original);
}

#[test]
fn a_new_gesture_starts_a_new_style_step() {
    let mut layer = Layer::default();
    rect(&mut layer, (4.0, 4.0), (104.0, 104.0));
    let original = layer.committed()[0].style();

    layer.set_size(10.0);
    // Moving the shape ends the style run: the next restyle needs its own
    // snapshot, or undo would step back past the move as well.
    assert_eq!(layer.begin_edit(4.0, 40.0), EditStart::Shape);
    layer.drag_edit(14.0, 50.0, [400.0, 400.0]);
    assert!(layer.end_edit());

    layer.set_color(0x22C55E);
    assert_eq!(layer.committed()[0].style().color, 0x22C55E);

    layer.undo();
    assert_eq!(layer.committed()[0].style().color, original.color);
    assert_eq!(layer.committed()[0].style().size, 10.0);
}

#[test]
fn a_press_drags_the_topmost_annotation() {
    let mut layer = Layer::default();
    rect(&mut layer, (4.0, 4.0), (204.0, 204.0));
    rect(&mut layer, (60.0, 60.0), (140.0, 140.0));
    // Pick the big one first, away from the small one on top of it.
    assert!(layer.select_at(4.0, 100.0));
    assert_eq!(layer.selected(), Some(0));
    assert_eq!(layer.begin_edit(60.0, 100.0), EditStart::Shape);
    assert_eq!(layer.selected(), Some(1), "the overlap drags the top shape");
}

#[test]
fn deleting_during_a_drag_drops_the_drag() {
    let mut layer = Layer::default();
    rect(&mut layer, (4.0, 4.0), (104.0, 104.0));
    rect(&mut layer, (200.0, 200.0), (300.0, 300.0));
    assert_eq!(layer.begin_edit(4.0, 40.0), EditStart::Shape);
    layer.drag_edit(14.0, 50.0, [400.0, 400.0]);
    assert!(layer.delete_selected());
    assert!(!layer.is_editing());

    // The neighbour moved into the deleted slot; the stale drag must not
    // follow it there.
    let neighbour = layer.committed()[0].bounds();
    layer.drag_edit(80.0, 80.0, [400.0, 400.0]);
    assert_eq!(layer.committed()[0].bounds(), neighbour);
}

#[test]
fn hit_test_picks_the_topmost_shape_and_clears_on_empty_space() {
    let mut layer = Layer::default();
    rect(&mut layer, (4.0, 4.0), (40.0, 40.0));
    rect(&mut layer, (10.0, 10.0), (24.0, 24.0));
    assert!(layer.select_at(12.0, 12.0));
    assert_eq!(layer.selected(), Some(1));
    assert!(!layer.select_at(300.0, 300.0));
    assert_eq!(layer.selected(), None);
}


#[test]
fn size_changes_text_and_step_in_the_baked_bitmap() {
    fn painted_pixels(font_size: f32) -> usize {
        let mut image = solid(120, 40, [0, 0, 0, 255]);
        let style = Style {
            color: 0xFFFFFF,
            size: font_size,
        };
        bake(
            &mut image,
            &[Shape::Text {
                at: [2.0, 2.0],
                text: "8".into(),
                text_style: TextStyle::Plain,
                text_font: TextFont::System,
                style,
            }],
            1.0,
        );
        image.pixels().filter(|p| p.0 != [0, 0, 0, 255]).count()
    }
    assert!(painted_pixels(32.0) > painted_pixels(12.0));
}

#[test]
fn only_irregular_shapes_keep_the_selection_outline() {
    let style = Style {
        color: 0xFFFFFF,
        size: 4.0,
    };
    let outlined = |shape: Shape| shape.shows_bounds_outline();
    assert!(outlined(Shape::Pen {
        points: vec![[0.0, 0.0], [10.0, 10.0]],
        pen_style: PenStyle::Normal,
        style,
    }));
    assert!(outlined(Shape::Text {
        at: [0.0, 0.0],
        text: "hi".into(),
        text_style: TextStyle::Plain,
        text_font: TextFont::System,
        style,
    }));
    // These show their own silhouette or their grab handles instead.
    assert!(!outlined(Shape::Rect {
        from: [0.0, 0.0],
        to: [40.0, 20.0],
        rect_style: RectStyle::Outline,
        style,
    }));
    assert!(!outlined(Shape::Mosaic {
        from: [0.0, 0.0],
        to: [40.0, 20.0],
        points: Vec::new(),
        mosaic_style: MosaicStyle::PixelRect,
        style,
    }));
    assert!(!outlined(Shape::Arrow {
        from: [0.0, 0.0],
        to: [40.0, 0.0],
        bends: Vec::new(),
        arrow_style: ArrowStyle::Classic,
        arrow_path: ArrowPath::Curve,
        style,
    }));
    assert!(!outlined(Shape::Line {
        from: [0.0, 0.0],
        to: [40.0, 0.0],
        bends: Vec::new(),
        line_style: LineStyle::Solid,
        arrow_path: ArrowPath::Curve,
        style,
    }));
    assert!(!outlined(Shape::Step {
        at: [20.0, 20.0],
        number: 1,
        step_style: StepStyle::Number,
        tail: None,
        style,
    }));
}

#[test]
fn text_edit_box_fits_the_line_and_the_font() {
    let pos = point(px(20.), px(30.));
    let empty = text_edit_box(pos, px(0.), px(16.));
    assert!(
        empty.size.width > px(8.),
        "empty draft still needs a visible box"
    );

    let filled = text_edit_box(pos, px(120.), px(16.));
    assert!(filled.size.width >= px(120.));
    assert!(filled.size.width > empty.size.width);
    assert!(filled.origin.x < pos.x && filled.origin.y < pos.y);
    // The caret at the end of the line stays inside the frame.
    assert!(pos.x + px(120.) < filled.origin.x + filled.size.width);

    let larger_font = text_edit_box(pos, px(120.), px(32.));
    assert!(larger_font.size.height > filled.size.height);
}

#[test]
fn line_tool_bakes_a_straight_stroke() {
    let mut layer = Layer::default();
    layer.set_tool(Tool::Line);
    layer.pointer_down(4.0, 10.0);
    layer.pointer_move(40.0, 10.0);
    layer.pointer_up();
    assert_eq!(layer.committed().len(), 1);
    let line = &layer.committed()[0];
    assert_eq!(line.tool(), Tool::Line);
    assert_eq!(
        line.style().size,
        AnnotationTool::Line.default_style().size as f32
    );
    assert!(line.hits(20.0, 10.0));
    assert!(!line.hits(20.0, 20.0));

    let mut image = solid(48, 24, [0, 0, 0, 255]);
    bake(&mut image, layer.committed(), 1.0);
    assert_ne!(image.get_pixel(20, 10).0, [0, 0, 0, 255]);
    assert_eq!(image.get_pixel(20, 20).0, [0, 0, 0, 255]);
}

#[test]
fn line_click_without_drag_is_discarded_and_lines_move_with_the_selection() {
    let mut layer = Layer::default();
    layer.set_tool(Tool::Line);
    layer.pointer_down(5.0, 5.0);
    layer.pointer_up();
    assert!(layer.is_drawing_multi_arrow());
    assert!(layer.committed().is_empty(), "a click must not leave a dot");
    layer.cancel_draft();

    layer.pointer_down(4.0, 10.0);
    layer.pointer_move(40.0, 10.0);
    layer.pointer_up();
    assert!(layer.select_at(20.0, 10.0));
    layer.set_size(9.0);
    assert_eq!(layer.committed()[0].style().size, 9.0);
    assert_eq!(layer.config().line, AnnotationTool::Line.default_style());

    layer.translate(3.0, 4.0);
    let Shape::Line { from, to, .. } = &layer.committed()[0] else {
        panic!("line tool must produce a Line shape");
    };
    assert_eq!(*from, [7.0, 14.0]);
    assert_eq!(*to, [43.0, 14.0]);
}

#[test]
fn dragging_a_picked_line_moves_it_and_stays_inside_the_capture() {
    let mut layer = Layer::default();
    layer.set_tool(Tool::Line);
    layer.pointer_down(10.0, 10.0);
    layer.pointer_move(50.0, 10.0);
    layer.pointer_up();

    // Grab away from endpoints (10, 50) and midpoint handle (30).
    assert!(layer.select_at(20.0, 10.0));
    assert_eq!(layer.begin_edit(20.0, 10.0), EditStart::Shape);
    // 60 wide viewport, line is 40 wide and starts at 10: at most +10.
    layer.drag_edit(75.0, 18.0, [60.0, 40.0]);
    assert!(layer.end_edit());

    let Shape::Line { from, to, .. } = &layer.committed()[0] else {
        panic!("line tool must produce a Line shape");
    };
    assert_eq!(*from, [20.0, 18.0]);
    assert_eq!(*to, [60.0, 18.0]);
}

#[test]
fn a_drag_pinned_at_the_edge_reports_no_move() {
    let mut layer = Layer::default();
    layer.set_tool(Tool::Pen);
    layer.pointer_down(30.0, 30.0);
    layer.pointer_move(60.0, 30.0);
    layer.pointer_up();

    assert_eq!(layer.begin_edit(45.0, 30.0), EditStart::Shape);
    assert!(layer.drag_edit(-40.0, -40.0, [100.0, 100.0]));
    // Past the corner the clamp yields the offset already applied, so the
    // canvas must not be repainted again for the same position.
    assert!(!layer.drag_edit(-80.0, -80.0, [100.0, 100.0]));
    let (x, y, _, _) = layer.committed()[0].extents();
    assert_eq!((x, y), (0.0, 0.0), "the stroke stops at the capture edge");
    assert!(layer.end_edit());
}

#[test]
fn a_plain_click_on_the_pick_adds_no_history_step() {
    let mut layer = Layer::default();
    layer.pointer_down(10.0, 10.0);
    layer.pointer_move(60.0, 50.0);
    layer.pointer_up();
    let history = layer.history.len();

    layer.select_at(10.0, 10.0);
    assert_eq!(layer.begin_edit(45.0, 10.0), EditStart::Shape);
    assert!(!layer.end_edit());
    assert_eq!(layer.history.len(), history);
}

#[test]
fn corner_handle_resizes_a_rect_around_the_opposite_corner() {
    let mut layer = Layer::default();
    layer.pointer_down(10.0, 10.0);
    layer.pointer_move(60.0, 50.0);
    layer.pointer_up();

    layer.select_at(10.0, 10.0);
    assert_eq!(layer.begin_edit(10.0, 10.0), EditStart::Handle);
    layer.drag_edit(20.0, 24.0, [100.0, 100.0]);
    assert!(layer.end_edit());

    let Shape::Rect { from, to, .. } = &layer.committed()[0] else {
        panic!("rect tool must produce a Rect shape");
    };
    assert_eq!(*from, [20.0, 24.0]);
    assert_eq!(*to, [60.0, 50.0], "the opposite corner must not move");
}

#[test]
fn a_handle_drag_cannot_collapse_or_escape_the_capture() {
    let mut layer = Layer::default();
    layer.pointer_down(10.0, 10.0);
    layer.pointer_move(60.0, 50.0);
    layer.pointer_up();

    layer.select_at(10.0, 10.0);
    assert_eq!(layer.begin_edit(10.0, 10.0), EditStart::Handle);
    // Way past the opposite corner and outside the viewport.
    layer.drag_edit(300.0, -40.0, [100.0, 100.0]);
    layer.end_edit();

    let Shape::Rect { from, to, .. } = &layer.committed()[0] else {
        panic!("rect tool must produce a Rect shape");
    };
    assert_eq!(*from, [58.0, 0.0], "kept MIN_SPAN and clamped to the top");
    assert_eq!(*to, [60.0, 50.0]);
}

#[test]
fn double_click_text_edits_in_place_instead_of_appending() {
    let mut layer = Layer::default();
    layer.set_tool(Tool::Text);
    layer.pointer_down(10.0, 10.0);
    layer.insert_text("hi");
    layer.pointer_up();
    layer.commit();
    assert_eq!(layer.committed().len(), 1);

    assert!(layer.begin_text_edit(12.0, 12.0));
    assert_eq!(layer.draft_text(), Some("hi"));
    layer.insert_text("!");
    layer.commit();

    assert_eq!(layer.committed().len(), 1, "edit must replace, not append");
    let Shape::Text { text, .. } = &layer.committed()[0] else {
        panic!("text tool must produce a Text shape");
    };
    assert_eq!(text, "hi!");
}

#[test]
fn double_click_from_the_text_tool_reopens_the_existing_text() {
    let mut layer = Layer::default();
    layer.set_tool(Tool::Text);
    layer.pointer_down(10.0, 10.0);
    layer.insert_text("old");
    layer.commit();

    // First click of the double click opens an empty draft on top.
    layer.pointer_down(12.0, 12.0);
    assert_eq!(layer.draft_text(), Some(""));
    // Second click reopens the text underneath instead of the empty draft.
    assert!(layer.begin_text_edit(12.0, 12.0));
    assert_eq!(layer.draft_text(), Some("old"));
    layer.insert_text("!");
    layer.commit();

    assert_eq!(layer.committed().len(), 1);
    let Shape::Text { text, .. } = &layer.committed()[0] else {
        panic!("text tool must produce a Text shape");
    };
    assert_eq!(text, "old!");
}

#[test]
fn cancelling_a_text_edit_restores_the_original() {
    let mut layer = Layer::default();
    layer.set_tool(Tool::Text);
    layer.pointer_down(10.0, 10.0);
    layer.insert_text("keep");
    layer.pointer_up();
    layer.commit();

    assert!(layer.begin_text_edit(12.0, 12.0));
    layer.insert_text(" and drop this");
    layer.cancel_draft();

    let Shape::Text { text, .. } = &layer.committed()[0] else {
        panic!("text tool must produce a Text shape");
    };
    assert_eq!(text, "keep");
}

#[test]
fn undo_reverts_a_move_and_a_text_edit() {
    let mut layer = Layer::default();
    layer.set_tool(Tool::Line);
    layer.pointer_down(10.0, 10.0);
    layer.pointer_move(50.0, 10.0);
    layer.pointer_up();

    layer.select_at(20.0, 10.0);
    layer.begin_edit(20.0, 10.0);
    layer.drag_edit(25.0, 15.0, [80.0, 80.0]);
    layer.end_edit();
    let moved = layer.committed()[0].extents();
    assert_eq!(moved, (15.0, 15.0, 40.0, 0.0));

    layer.undo();
    assert_eq!(layer.committed()[0].extents(), (10.0, 10.0, 40.0, 0.0));

    layer.set_tool(Tool::Text);
    layer.pointer_down(40.0, 40.0);
    layer.insert_text("mm");
    layer.pointer_up();
    layer.commit();
    layer.begin_text_edit(42.0, 42.0);
    layer.insert_text("!");
    layer.commit();
    layer.undo();
    let Shape::Text { text, .. } = &layer.committed()[1] else {
        panic!("text tool must produce a Text shape");
    };
    assert_eq!(text, "mm");
}

#[test]
fn upward_translation_also_moves_undo_history_and_drafts() {
    let mut layer = Layer::default();
    layer.set_tool(Tool::Line);
    layer.pointer_down(10.0, 10.0);
    layer.pointer_move(50.0, 10.0);
    layer.pointer_up();
    layer.select_at(20.0, 10.0);
    layer.begin_edit(20.0, 10.0);
    layer.drag_edit(25.0, 20.0, [80.0, 80.0]);
    layer.end_edit();

    layer.translate(0.0, 100.0);
    assert_eq!(layer.committed()[0].extents(), (15.0, 120.0, 40.0, 0.0));
    layer.undo();
    assert_eq!(layer.committed()[0].extents(), (10.0, 110.0, 40.0, 0.0));

    layer.set_tool(Tool::Text);
    layer.pointer_down(40.0, 40.0);
    layer.translate(0.0, 25.0);
    assert_eq!(layer.draft_origin(), Some([40.0, 65.0]));
}

#[test]
fn every_line_style_bakes_straight_and_bent_lines() {
    for line_style in LineStyle::ALL {
        for path in ArrowPath::ALL {
            let mut image = solid(160, 80, [0, 0, 0, 255]);
            let shape = Shape::Line {
                from: [16.0, 40.0],
                to: [144.0, 40.0],
                bends: vec![[80.0, 18.0]],
                line_style,
                arrow_path: path,
                style: Style {
                    color: 0xEF4444,
                    size: 4.0,
                },
            };
            bake(&mut image, &[shape], 1.0);
            let painted = image.pixels().filter(|p| p.0 != [0, 0, 0, 255]).count();
            assert!(
                painted > 40,
                "{line_style:?} ({path:?}) must paint visible pixels, got {painted}"
            );
        }
    }
}

#[test]
fn line_style_can_be_changed_on_selection_and_undone() {
    let mut layer = Layer::default();
    layer.set_tool(Tool::Line);
    layer.set_line_style(LineStyle::Dashed);
    assert_eq!(layer.line_style(), LineStyle::Dashed);

    layer.pointer_down(10.0, 20.0);
    layer.pointer_move(90.0, 20.0);
    layer.pointer_up();
    assert_eq!(layer.selected(), Some(0));
    assert_eq!(layer.line_style(), LineStyle::Dashed);

    layer.set_line_style(LineStyle::Wavy);
    assert_eq!(layer.line_style(), LineStyle::Wavy);
    assert_eq!(layer.config().line_style, LineStyle::Dashed);

    layer.undo();
    assert_eq!(layer.committed().len(), 1);
    let Shape::Line { line_style, .. } = &layer.committed()[0] else {
        panic!("expected Line shape");
    };
    assert_eq!(*line_style, LineStyle::Dashed);
}

#[test]
fn undo_and_redo_restore_edits_and_translate_redo_stack() {
    let mut layer = Layer::default();
    assert!(!layer.can_redo());

    rect(&mut layer, (10.0, 10.0), (50.0, 50.0));
    layer.set_color(0x22C55E);
    assert_eq!(layer.committed()[0].style().color, 0x22C55E);

    layer.undo();
    assert!(layer.can_redo());
    assert_eq!(layer.committed()[0].style().color, Style::default().color);

    layer.translate(0.0, 20.0);
    layer.redo();
    assert!(!layer.can_redo());
    assert_eq!(layer.committed()[0].style().color, 0x22C55E);
    assert_eq!(layer.committed()[0].extents(), (10.0, 30.0, 40.0, 40.0));

    // A fresh edit after undo clears the redo stack.
    layer.undo();
    assert!(layer.can_redo());
    rect(&mut layer, (80.0, 80.0), (120.0, 120.0));
    assert!(!layer.can_redo());
    assert_eq!(layer.committed().len(), 2);
}

#[test]
fn shift_constrains_rects_to_squares_and_lines_to_45_degree_angles() {
    let mut layer = Layer::default();
    layer.set_tool(Tool::Rect);
    layer.pointer_down(10.0, 20.0);
    layer.pointer_move_constrained(70.0, 45.0, true);
    layer.pointer_up();
    let (_, _, w, h) = layer.committed()[0].extents();
    assert!((w - h).abs() < 1e-3, "expected square, got {w}x{h}");

    layer.set_tool(Tool::Line);
    layer.pointer_down(10.0, 50.0);
    layer.pointer_move_constrained(110.0, 60.0, true);
    layer.pointer_up();
    let Shape::Line { from, to, .. } = &layer.committed()[1] else {
        panic!("expected Line");
    };
    let (from, to) = (*from, *to);
    assert!((to[1] - from[1]).abs() < 1e-3, "expected horizontal snap");

    // 45-degree snap while dragging the end handle.
    layer.select_at(50.0, 50.0);
    assert_eq!(layer.begin_edit(to[0], to[1]), EditStart::Handle);
    layer.drag_edit_constrained(80.0, 115.0, [200.0, 200.0], true);
    layer.end_edit();
    let Shape::Line { from, to, .. } = &layer.committed()[1] else {
        panic!("expected Line");
    };
    let dx = (to[0] - from[0]).abs();
    let dy = (to[1] - from[1]).abs();
    assert!((dx - dy).abs() < 1e-2, "expected 45-deg snap, got dx={dx} dy={dy}");
}

#[test]
fn nudge_and_duplicate_selected_shapes_clamp_and_undo() {
    let mut layer = Layer::default();
    rect(&mut layer, (10.0, 10.0), (50.0, 50.0));
    assert!(layer.nudge_selected(1.0, 0.0, [100.0, 100.0]));
    assert!(layer.nudge_selected(10.0, 5.0, [100.0, 100.0]));
    assert_eq!(layer.committed()[0].extents(), (21.0, 15.0, 40.0, 40.0));

    // Repeated nudges coalesce into one undo step.
    layer.undo();
    assert_eq!(layer.committed()[0].extents(), (10.0, 10.0, 40.0, 40.0));

    // Duplicate creates an offset copy and selects it.
    assert!(layer.select_at(10.0, 20.0));
    assert!(layer.duplicate_selected([100.0, 100.0]));
    assert_eq!(layer.committed().len(), 2);
    assert_eq!(layer.selected(), Some(1));
    assert_eq!(layer.committed()[1].extents(), (24.0, 24.0, 40.0, 40.0));

    // Duplicating a Step advances the number.
    layer.set_tool(Tool::Step);
    layer.pointer_down(30.0, 30.0);
    assert!(layer.duplicate_selected([100.0, 100.0]));
    let Shape::Step { number, .. } = &layer.committed()[3] else {
        panic!("expected Step");
    };
    assert_eq!(*number, 2);
}

#[test]
fn every_rect_style_bakes_and_hits_appropriately() {
    for rect_style in RectStyle::ALL {
        let shape = Shape::Rect {
            from: [20.0, 20.0],
            to: [120.0, 80.0],
            rect_style,
            style: Style {
                color: 0x3B82F6,
                size: 4.0,
            },
        };
        let mut image = solid(160, 100, [0, 0, 0, 255]);
        bake(&mut image, std::slice::from_ref(&shape), 1.0);
        let painted = image.pixels().filter(|p| p.0 != [0, 0, 0, 255]).count();
        assert!(painted > 80, "{rect_style:?} must paint visible pixels");
        let interior_hit = shape.hits(70.0, 50.0);
        match rect_style {
            RectStyle::FilledRect | RectStyle::FilledEllipse => assert!(interior_hit),
            _ => assert!(!interior_hit),
        }
    }
}

#[test]
fn highlighter_bakes_translucent_and_straight_mode_locks_two_points() {
    let mut layer = Layer::default();
    layer.set_tool(Tool::Pen);
    layer.set_pen_style(PenStyle::StraightHighlighter);
    layer.pointer_down(10.0, 20.0);
    layer.pointer_move_constrained(50.0, 24.0, true);
    layer.pointer_move_constrained(90.0, 22.0, true);
    layer.pointer_up();
    let Shape::Pen {
        points, pen_style, ..
    } = &layer.committed()[0]
    else {
        panic!("expected Pen");
    };
    assert_eq!(*pen_style, PenStyle::StraightHighlighter);
    assert_eq!(points.len(), 2);
    assert!((points[1][1] - points[0][1]).abs() < 1e-3);

    let mut image = solid(120, 60, [255, 255, 255, 255]);
    bake(&mut image, layer.committed(), 1.0);
    let px = image.get_pixel(50, 20).0;
    assert_ne!(px, [255, 255, 255, 255]);
    assert!(px[1] > 100, "highlighter should blend translucently, got {px:?}");
}

