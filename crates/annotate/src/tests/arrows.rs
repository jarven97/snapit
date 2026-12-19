use super::*;

#[test]
fn arrow_head_grows_at_every_slider_step() {
    let (min, max) = AnnotationTool::Arrow.size_range();
    let mut previous = 0.0;
    for size in min..=max {
        let head = arrow_head(size as f32);
        assert!(head > previous, "size {size} must enlarge the arrow head");
        previous = head;
    }
    // The default still looks like the old 14px head.
    let default = AnnotationTool::Arrow.default_style().size as f32;
    assert!((arrow_head(default) - 14.0).abs() < 2.0);
}

#[test]
fn baked_arrow_head_follows_the_size() {
    // Both renderers derive the head from `arrow_head(style.size)`; bake
    // proves the enlarged triangle really reaches the exported bitmap.
    fn pixel(size: f32) -> [u8; 4] {
        let mut image = solid(96, 56, [0, 0, 0, 255]);
        bake(
            &mut image,
            &[Shape::Arrow {
                from: [4.0, 20.0],
                to: [60.0, 20.0],
                bends: Vec::new(),
                arrow_style: ArrowStyle::Classic,
                arrow_path: ArrowPath::Curve,
                style: Style {
                    color: 0xFFFFFF,
                    size,
                },
            }],
            1.0,
        );
        image.get_pixel(38, 28).0
    }
    let bg = [0, 0, 0, 255];
    assert_eq!(pixel(2.0), bg, "thin arrow head must not reach (38, 28)");
    assert_ne!(pixel(12.0), bg, "thick arrow head must reach (38, 28)");
}

#[test]
fn short_arrow_never_turns_inside_out() {
    let (shaft, head) = arrow_geometry([0.0, 0.0], [10.0, 0.0], arrow_head(24.0)).unwrap();
    assert!(shaft[0] > 0.0 && shaft[0] < 10.0);
    assert!(head.iter().all(|p| (0.0..=10.0).contains(&p[0])));
}

#[test]
fn arrow_head_wing_is_pickable() {
    let shape = Shape::Arrow {
        from: [4.0, 20.0],
        to: [80.0, 20.0],
        bends: Vec::new(),
        arrow_style: ArrowStyle::Classic,
        arrow_path: ArrowPath::Curve,
        style: Style {
            color: 0xFFFFFF,
            size: 24.0,
        },
    };
    // Outside the shaft's hit slack, so only the triangle can pick it.
    assert!(shape.hits(36.0, 38.5));
    assert!(!shape.hits(36.0, 50.0));
}

#[test]
fn every_arrow_style_bakes_distinct_pixels_and_supports_undo() {
    let bg = [0, 0, 0, 255];
    for arrow_style in ArrowStyle::ALL {
        let mut image = solid(120, 48, bg);
        bake(
            &mut image,
            &[Shape::Arrow {
                from: [12.0, 24.0],
                to: [108.0, 24.0],
                bends: Vec::new(),
                arrow_style,
                arrow_path: ArrowPath::Curve,
                style: Style {
                    color: 0xFFFFFF,
                    size: 4.0,
                },
            }],
            1.0,
        );
        let lit = image.pixels().filter(|p| p.0 != bg).count();
        assert!(lit > 40, "arrow style {arrow_style:?} must paint pixels");
    }

    // Double-headed arrow exposes hit-testing on its start head too.
    let double = Shape::Arrow {
        from: [12.0, 40.0],
        to: [120.0, 40.0],
        bends: Vec::new(),
        arrow_style: ArrowStyle::Double,
        arrow_path: ArrowPath::Curve,
        style: Style {
            color: 0xFFFFFF,
            size: 20.0,
        },
    };
    assert!(double.hits(45.0, 52.0));

    let mut layer = Layer::default();
    layer.set_tool(Tool::Arrow);
    layer.set_arrow_style(ArrowStyle::Tapered);
    assert_eq!(layer.config().arrow_style, ArrowStyle::Tapered);
    rect(&mut layer, (10.0, 10.0), (80.0, 10.0));
    assert_eq!(layer.arrow_style(), ArrowStyle::Tapered);
    layer.set_arrow_style(ArrowStyle::Dashed);
    assert_eq!(layer.arrow_style(), ArrowStyle::Dashed);
    assert_eq!(layer.config().arrow_style, ArrowStyle::Tapered);
    layer.undo();
    assert_eq!(layer.arrow_style(), ArrowStyle::Tapered);
}

#[test]
fn midpoint_handle_bends_snaps_straight_and_removes_on_double_click() {
    let mut layer = Layer::default();
    layer.set_tool(Tool::Arrow);
    rect(&mut layer, (10.0, 50.0), (110.0, 50.0));
    assert_eq!(layer.selected(), Some(0));

    // Grab midpoint (60, 50) and drag down to (60, 90).
    assert_eq!(layer.begin_edit(60.0, 50.0), EditStart::Handle);
    assert!(layer.drag_edit(60.0, 90.0, [200.0, 200.0]));
    assert!(layer.end_edit());
    let Shape::Arrow { bends, .. } = &layer.committed()[0] else {
        panic!("expected Arrow");
    };
    assert_eq!(bends, &[[60.0, 90.0]]);

    // Dragging within BEND_SNAP_STRAIGHT of the chord snaps back straight.
    assert_eq!(layer.begin_edit(60.0, 90.0), EditStart::Handle);
    assert!(layer.drag_edit(60.0, 52.0, [200.0, 200.0]));
    assert!(layer.end_edit());
    let Shape::Arrow { bends, .. } = &layer.committed()[0] else {
        panic!("expected Arrow");
    };
    assert!(bends.is_empty(), "near-chord bend should snap straight");

    // Re-bend and double-click the bend handle to remove it.
    assert_eq!(layer.begin_edit(60.0, 50.0), EditStart::Handle);
    layer.drag_edit(60.0, 90.0, [200.0, 200.0]);
    layer.end_edit();
    assert!(layer.remove_bend_at(60.0, 90.0));
    let Shape::Arrow { bends, .. } = &layer.committed()[0] else {
        panic!("expected Arrow");
    };
    assert!(bends.is_empty());
}

#[test]
fn click_click_double_click_draws_multi_bend_arrow_and_bakes_both_paths() {
    let mut layer = Layer::default();
    layer.set_tool(Tool::Arrow);
    // First click places start point and enters multi-bend mode.
    layer.pointer_down(10.0, 20.0);
    layer.pointer_up();
    assert!(layer.is_drawing_multi_arrow());

    // Hover updates rubber-band preview; single click places bend 1 & bend 2.
    assert!(layer.pointer_hover(60.0, 20.0));
    assert!(layer.click_multi_arrow(60.0, 20.0, false));
    assert!(layer.click_multi_arrow(60.0, 80.0, false));
    // Double-click at end point (first click placed a bend at 110,80; second commits).
    assert!(layer.click_multi_arrow(110.0, 80.0, false));
    assert!(layer.click_multi_arrow(110.0, 80.0, true));
    assert!(!layer.is_drawing_multi_arrow());
    assert_eq!(layer.committed().len(), 1);

    let Shape::Arrow {
        from, to, bends, ..
    } = &layer.committed()[0]
    else {
        panic!("expected Arrow");
    };
    assert_eq!(*from, [10.0, 20.0]);
    assert_eq!(*to, [110.0, 80.0]);
    assert_eq!(bends, &[[60.0, 20.0], [60.0, 80.0]]);

    // Both Curve and Polyline paths bake visible pixels across all arrow styles.
    let bg = [0, 0, 0, 255];
    for arrow_path in ArrowPath::ALL {
        for arrow_style in ArrowStyle::ALL {
            let mut image = solid(140, 110, bg);
            bake(
                &mut image,
                &[Shape::Arrow {
                    from: [10.0, 20.0],
                    to: [110.0, 80.0],
                    bends: vec![[60.0, 20.0], [60.0, 80.0]],
                    arrow_style,
                    arrow_path,
                    style: Style {
                        color: 0xFFFFFF,
                        size: 4.0,
                    },
                }],
                1.0,
            );
            let lit = image.pixels().filter(|p| p.0 != bg).count();
            assert!(
                lit > 80,
                "curved/multi-bend arrow {arrow_style:?}/{arrow_path:?} must paint pixels"
            );
        }
    }
}

#[test]
fn multi_bend_arrow_backspace_cancel_translate_and_hdr_bake() {
    let mut layer = Layer::default();
    layer.set_tool(Tool::Arrow);
    // Click start, add 2 bends, pop 1 with Backspace, then Esc cancels draft.
    layer.pointer_down(10.0, 10.0);
    layer.pointer_up();
    assert!(layer.is_drawing_multi_arrow());
    layer.click_multi_arrow(40.0, 10.0, false);
    layer.click_multi_arrow(40.0, 40.0, false);
    layer.backspace();
    assert!(layer.is_drawing_multi_arrow());
    layer.backspace();
    assert!(layer.is_drawing_multi_arrow());
    layer.backspace();
    assert!(!layer.is_drawing_multi_arrow());
    assert!(layer.committed().is_empty());

    // Commit a curved arrow, translate it, and verify bends move together.
    layer.pointer_down(10.0, 10.0);
    layer.pointer_up();
    layer.click_multi_arrow(50.0, 10.0, false);
    layer.click_multi_arrow(90.0, 50.0, false);
    layer.click_multi_arrow(90.0, 50.0, true);
    layer.translate(15.0, 25.0);
    let Shape::Arrow {
        from, to, bends, ..
    } = &layer.committed()[0]
    else {
        panic!("expected Arrow");
    };
    assert_eq!(*from, [25.0, 35.0]);
    assert_eq!(*to, [105.0, 75.0]);
    assert_eq!(bends, &[[65.0, 35.0]]);

    // Degenerate zero-length arrow with coincident bends never panics on hit or bake.
    let degenerate = Shape::Arrow {
        from: [20.0, 20.0],
        to: [20.0, 20.0],
        bends: vec![[20.0, 20.0]],
        arrow_style: ArrowStyle::Tapered,
        arrow_path: ArrowPath::Curve,
        style: Style::default(),
    };
    assert!(!degenerate.is_meaningful());
    let mut img = solid(40, 40, [0, 0, 0, 255]);
    bake(&mut img, &[degenerate], 1.0);

    // Curved/multi-bend arrows also bake into linear HDR buffers.
    let hdr = hdr_sample(120, 100, &vec![[0.0; 3]; 120 * 100]);
    let before = hdr.as_bytes().to_vec();
    let baked_hdr = bake_hdr(hdr, layer.committed(), 1.0).unwrap();
    assert_ne!(baked_hdr.as_bytes(), before);
}

#[test]
fn arrow_render_plan_covers_all_styles_and_rejects_degenerate_spans() {
    for path in ArrowPath::ALL {
        for style in ArrowStyle::ALL {
            assert!(
                build_arrow_render_plan([10.0, 10.0], &[], [10.5, 10.0], style, path, 4.0)
                    .is_none(),
                "degenerate short span must yield None"
            );
            let plan = build_arrow_render_plan(
                [10.0, 20.0],
                &[[60.0, 10.0], [80.0, 70.0]],
                [140.0, 60.0],
                style,
                path,
                4.0,
            )
            .expect("valid arrow must produce a render plan");
            match (style, plan) {
                (ArrowStyle::Classic, ArrowRenderPlan::Classic { shaft, .. }) => {
                    assert!(shaft.len() >= 2);
                }
                (ArrowStyle::Hollow, ArrowRenderPlan::Hollow { shaft, .. }) => {
                    assert!(shaft.len() >= 2);
                }
                (ArrowStyle::Tapered, ArrowRenderPlan::Tapered { polygon }) => {
                    assert!(polygon.len() >= 7);
                }
                (ArrowStyle::Barbed, ArrowRenderPlan::Barbed { shaft, .. }) => {
                    assert!(shaft.len() >= 2);
                }
                (ArrowStyle::Open, ArrowRenderPlan::Open { spine, .. }) => {
                    assert!(spine.len() >= 2);
                }
                (ArrowStyle::Dashed, ArrowRenderPlan::Dashed { segments, .. }) => {
                    assert!(!segments.is_empty());
                }
                (ArrowStyle::Dot, ArrowRenderPlan::Dot { shaft, dot_radius, .. }) => {
                    assert!(shaft.len() >= 2);
                    assert!(dot_radius > 0.0);
                }
                (ArrowStyle::Double, ArrowRenderPlan::Double { shaft, .. }) => {
                    assert!(shaft.len() >= 2);
                }
                (ArrowStyle::HollowDouble, ArrowRenderPlan::HollowDouble { shaft, .. }) => {
                    assert!(shaft.len() >= 2);
                }
                _ => panic!("render plan variant mismatch for {style:?}"),
            }
        }
    }
}


#[test]
fn line_supports_midpoint_bend_multi_bend_and_path_switching() {
    let mut layer = Layer::default();
    layer.set_tool(Tool::Line);
    // Drag straight line
    layer.pointer_down(10.0, 20.0);
    layer.pointer_move(110.0, 20.0);
    layer.pointer_up();
    assert_eq!(layer.committed().len(), 1);
    assert!(!layer.is_drawing_multi_arrow());

    // Straight line exposes Start, Midpoint, End handles
    let handles: Vec<Handle> = layer
        .selected_handles()
        .iter()
        .map(|(handle, _)| *handle)
        .collect();
    assert_eq!(handles, vec![Handle::Start, Handle::Midpoint, Handle::End]);

    // Drag midpoint to bend the line
    assert_eq!(layer.begin_edit(60.0, 20.0), EditStart::Handle);
    assert!(layer.drag_edit(60.0, 70.0, [200.0, 200.0]));
    layer.end_edit();
    let Shape::Line { bends, arrow_path, .. } = &layer.committed()[0] else {
        panic!("expected Line");
    };
    assert_eq!(bends.as_slice(), &[[60.0, 70.0]]);
    assert_eq!(*arrow_path, ArrowPath::Curve);

    // Toggle Curve <-> Polyline on the selected line
    layer.set_arrow_path(ArrowPath::Polyline);
    assert_eq!(layer.arrow_path(), ArrowPath::Polyline);
    let Shape::Line { arrow_path, .. } = &layer.committed()[0] else {
        panic!("expected Line");
    };
    assert_eq!(*arrow_path, ArrowPath::Polyline);

    // Double-click bend handle removes the bend
    assert!(layer.remove_bend_at(60.0, 70.0));
    let Shape::Line { bends, .. } = &layer.committed()[0] else {
        panic!("expected Line");
    };
    assert!(bends.is_empty());

    // Click enters multi-bend mode for Line, Backspace pops bend, double-click finishes
    layer.deselect();
    layer.pointer_down(20.0, 30.0);
    layer.pointer_up();
    assert!(layer.is_drawing_multi_arrow());
    assert!(layer.pointer_hover(80.0, 30.0));
    assert!(layer.click_multi_arrow(80.0, 30.0, false));
    assert!(layer.click_multi_arrow(80.0, 90.0, false));
    layer.backspace();
    assert!(layer.is_drawing_multi_arrow());
    assert!(layer.click_multi_arrow(140.0, 90.0, false));
    assert!(layer.click_multi_arrow(140.0, 90.0, true));
    assert!(!layer.is_drawing_multi_arrow());
    assert_eq!(layer.committed().len(), 2);
    let Shape::Line { bends, .. } = &layer.committed()[1] else {
        panic!("expected Line");
    };
    assert_eq!(bends.as_slice(), &[[80.0, 30.0]]);

    // Baking a curved/polyline Line renders pixels on the canvas
    let mut canvas = RgbaImage::from_pixel(180, 120, image::Rgba([0, 0, 0, 255]));
    bake(&mut canvas, layer.committed(), 1.0);
    let painted = canvas
        .pixels()
        .filter(|px| px.0[0] > 0 || px.0[1] > 0 || px.0[2] > 0)
        .count();
    assert!(painted > 50, "expected baked lines to paint pixels");
}
