use super::super::*;
use super::{make_document, viewport_frame};

#[test]
fn fixed_sidebars_keep_top_once_and_extend_background_below() {
    let width = 800u32;
    let view_h = 480u32;
    let doc_h = 1600u32;
    let left_w = 200u32;
    let right_w = 160u32;
    let center_doc = make_document(width, doc_h);
    let left_bg = image::Rgba([242, 244, 248, 255]);
    let right_bg = image::Rgba([245, 246, 250, 255]);
    let divider = image::Rgba([210, 214, 222, 255]);

    let make_frame = |scroll_y: u32| -> RgbaImage {
        let mut img = viewport_frame(&center_doc, scroll_y, view_h, 0, 0, false, false);
        for y in 0..view_h {
            // Static left sidebar with menu items & 1 px right divider.
            for x in 0..left_w {
                let mut p = left_bg;
                if x == left_w - 1 {
                    p = divider;
                } else if y % 36 >= 10 && y % 36 < 22 && (16..left_w - 16).contains(&x) {
                    let item = y / 36;
                    if x % 9 < 6 {
                        p = image::Rgba([
                            40 + ((item * 19) % 80) as u8,
                            55,
                            95 + ((item * 23) % 90) as u8,
                            255,
                        ]);
                    }
                }
                img.put_pixel(x, y, p);
            }
            // Static right outline sidebar with 1 px left divider.
            let right_start = width - right_w;
            for x in right_start..width {
                let mut p = right_bg;
                if x == right_start {
                    p = divider;
                } else if y % 32 >= 8
                    && y % 32 < 18
                    && (right_start + 12..width - 24).contains(&x)
                {
                    let item = y / 32;
                    if x % 8 < 5 {
                        p = image::Rgba([70, 80 + ((item * 17) % 80) as u8, 120, 255]);
                    }
                }
                img.put_pixel(x, y, p);
            }
        }
        img
    };

    let mut stitcher = Stitcher::new(StitchConfig::default());
    for scroll_y in [0u32, 90, 200, 340, 500, 680, 880, 1020, 1120] {
        let _ = stitcher.feed(make_frame(scroll_y));
    }

    let (fl, fr) = stitcher.fixed_sidebars();
    assert!(fl >= left_w - 12 && fl <= left_w + 12, "fl={fl}");
    assert!(fr >= right_w - 12 && fr <= right_w + 12, "fr={fr}");

    let assembled = stitcher.assemble().unwrap().unwrap();
    assert_eq!(assembled.dimensions(), (width, doc_h));

    let top_frame = make_frame(0);
    let left_layout = stitcher.left_sidebar.as_ref().expect("left layout");
    let right_layout = stitcher.right_sidebar.as_ref().expect("right layout");
    assert!(left_layout.top_h > 0 && left_layout.bottom_h > 0);
    assert!(right_layout.top_h > 0 && right_layout.bottom_h > 0);

    for y in 0..left_layout.top_h {
        for x in 0..left_w {
            assert_eq!(assembled.get_pixel(x, y), top_frame.get_pixel(x, y));
        }
    }
    for y in left_layout.top_h..doc_h - left_layout.bottom_h {
        assert_eq!(*assembled.get_pixel(40, y), left_bg, "y={y}");
        assert_eq!(*assembled.get_pixel(left_w - 1, y), divider, "y={y}");
    }
    for i in 0..left_layout.bottom_h {
        let fy = view_h - left_layout.bottom_h + i;
        let ay = doc_h - left_layout.bottom_h + i;
        for x in 0..left_w {
            assert_eq!(
                assembled.get_pixel(x, ay),
                top_frame.get_pixel(x, fy),
                "left bottom mismatch at ({x}, {ay})"
            );
        }
    }

    for y in 0..right_layout.top_h {
        for x in width - right_w..width {
            assert_eq!(assembled.get_pixel(x, y), top_frame.get_pixel(x, y));
        }
    }
    for y in right_layout.top_h..doc_h - right_layout.bottom_h {
        assert_eq!(*assembled.get_pixel(width - 40, y), right_bg, "y={y}");
        assert_eq!(*assembled.get_pixel(width - right_w, y), divider, "y={y}");
    }
    for i in 0..right_layout.bottom_h {
        let fy = view_h - right_layout.bottom_h + i;
        let ay = doc_h - right_layout.bottom_h + i;
        for x in width - right_w..width {
            assert_eq!(
                assembled.get_pixel(x, ay),
                top_frame.get_pixel(x, fy),
                "right bottom mismatch at ({x}, {ay})"
            );
        }
    }

    for y in 0..doc_h {
        for x in left_w + 16..width - right_w - 24 {
            assert_eq!(
                assembled.get_pixel(x, y),
                center_doc.get_pixel(x, y),
                "center mismatch at ({x}, {y})"
            );
        }
    }
}

#[test]
fn plain_white_margins_are_not_treated_as_fixed_sidebars() {
    let width = 800u32;
    let doc_h = 1400u32;
    let mut doc = RgbaImage::from_pixel(width, doc_h, image::Rgba([255, 255, 255, 255]));
    for y in 0..doc_h {
        let band = y / 40;
        // Centered column 240..560 for most of the document, plus a full-width
        // textured banner at y=900..960 that must stay untouched.
        let x_range = if (900..960).contains(&y) {
            20..width - 20
        } else {
            240..560
        };
        for x in x_range {
            if y % 40 == 0 {
                doc.put_pixel(x, y, image::Rgba([220, 224, 232, 255]));
            } else if y % 40 >= 10 && y % 40 < 24 && x % 10 < 6 {
                let row_shade = ((y % 40 - 10) * 11) as u8;
                doc.put_pixel(
                    x,
                    y,
                    image::Rgba([
                        40 + ((band * 31 + u32::from(row_shade)) % 160) as u8,
                        60 + ((band * 67) % 150) as u8,
                        110,
                        255,
                    ]),
                );
            }
        }
    }
    let mut stitcher = Stitcher::new(StitchConfig::default());
    for scroll_y in [0u32, 120, 260, 420, 600, 780, 920] {
        let _ = stitcher.feed(viewport_frame(&doc, scroll_y, 480, 0, 0, false, false));
    }
    assert_eq!(stitcher.fixed_sidebars(), (0, 0));
    let assembled = stitcher.assemble().unwrap().unwrap();
    assert_eq!(assembled.dimensions(), doc.dimensions());
    assert_eq!(assembled.as_raw(), doc.as_raw());
}

#[test]
fn git_graph_adjacent_to_left_sidebar_is_not_swallowed_into_fixed_left() {
    // UGit layout: static left file tree (0..180), scrolling multi-lane git
    // graph (180..360) with vertical rails + horizontal connectors + dots,
    // scrolling commit list (360..760), and static right inspector (760..960).
    let width = 960u32;
    let view_h = 480u32;
    let doc_h = 1800u32;
    let left_w = 180u32;
    let right_w = 200u32;
    let bg = image::Rgba([28, 30, 36, 255]);
    let left_bg = image::Rgba([34, 36, 44, 255]);
    let right_bg = image::Rgba([32, 34, 42, 255]);
    let divider = image::Rgba([62, 66, 78, 255]);

    let mut center_doc = RgbaImage::from_pixel(width, doc_h, bg);
    for y in 0..doc_h {
        let row_idx = y / 36;
        // 10 dense vertical branch rails right next to the left sidebar.
        for lane in 0..10u32 {
            let rx = left_w + 16 + lane * 16;
            let color = image::Rgba([
                80 + ((lane * 47) % 160) as u8,
                90 + ((lane * 83) % 150) as u8,
                110 + ((lane * 113) % 130) as u8,
                255,
            ]);
            for dx in 0..2 {
                center_doc.put_pixel(rx + dx, y, color);
            }
        }
        // Commit dot + horizontal branch line every 36 px.
        if y % 36 >= 14 && y % 36 < 20 {
            let active_lane = row_idx % 10;
            let dot_x = left_w + 16 + active_lane * 16;
            for x in dot_x..left_w + 176 {
                center_doc.put_pixel(x, y, image::Rgba([220, 180, 90, 255]));
            }
        }
        // Commit message / author / hash columns.
        if y % 36 >= 10 && y % 36 < 24 {
            for x in 380..730u32 {
                let cell = x / 8;
                if (row_idx.wrapping_mul(31) + cell) % 3 != 0 && x % 8 < 5 {
                    center_doc.put_pixel(
                        x,
                        y,
                        image::Rgba([
                            180 + ((row_idx * 23) % 60) as u8,
                            185 + ((cell * 17) % 55) as u8,
                            205,
                            255,
                        ]),
                    );
                }
            }
        }
    }

    let make_frame = |scroll_y: u32| -> RgbaImage {
        let mut img = viewport_frame(&center_doc, scroll_y, view_h, 0, 0, false, false);
        for y in 0..view_h {
            for x in 0..left_w {
                let mut p = left_bg;
                if x == left_w - 1 {
                    p = divider;
                } else if y % 32 >= 8 && y % 32 < 20 && (16..left_w - 18).contains(&x) && x % 8 < 5 {
                    let item = y / 32;
                    p = image::Rgba([140 + ((item * 17) % 80) as u8, 175, 210, 255]);
                }
                img.put_pixel(x, y, p);
            }
            let r0 = width - right_w;
            for x in r0..width {
                let mut p = right_bg;
                if x == r0 {
                    p = divider;
                } else if y % 40 >= 10 && y % 40 < 22 && (r0 + 16..width - 20).contains(&x) && x % 7 < 4 {
                    let item = y / 40;
                    p = image::Rgba([170, 150 + ((item * 29) % 80) as u8, 200, 255]);
                }
                img.put_pixel(x, y, p);
            }
        }
        img
    };

    let mut stitcher = Stitcher::new(StitchConfig::default());
    for scroll_y in [0u32, 90, 200, 340, 500, 680, 880, 1100, 1320] {
        let _ = stitcher.feed(make_frame(scroll_y));
    }
    let (fl, fr) = stitcher.fixed_sidebars();
    assert!(fl <= left_w + 8, "git graph swallowed into fixed_left={fl}");
    assert!(fr >= right_w - 12 && fr <= right_w + 12, "fr={fr}");

    let assembled = stitcher.assemble().unwrap().unwrap();
    assert_eq!(assembled.dimensions(), (width, doc_h));
    // Verify git-graph rails and commit dots remain intact below viewport.
    for y in view_h..doc_h {
        for x in left_w + 16..left_w + 176 {
            assert_eq!(
                assembled.get_pixel(x, y),
                center_doc.get_pixel(x, y),
                "git graph pixel lost at ({x}, {y})"
            );
        }
    }
}

#[test]
fn narrow_static_right_sidebar_does_not_flap_to_zero() {
    let width = 760u32;
    let view_h = 480u32;
    let doc_h = 1600u32;
    let sticky_top = 48u32;
    let right_w = 72u32;
    let center_doc = make_document(width, doc_h);
    let right_bg = image::Rgba([28, 30, 36, 255]);
    let divider = image::Rgba([70, 74, 86, 255]);

    let make_frame = |scroll_y: u32| -> RgbaImage {
        let mut img = viewport_frame(&center_doc, scroll_y, view_h, sticky_top, 0, true, false);
        let r0 = width - right_w;
        for y in sticky_top..view_h {
            for x in r0..width {
                let mut p = right_bg;
                if x == r0 {
                    p = divider;
                } else if y % 48 >= 14 && y % 48 < 26 && (r0 + 10..width - 10).contains(&x) && x % 7 < 4 {
                    let item = y / 48;
                    p = image::Rgba([180, 160 + ((item * 19) % 70) as u8, 210, 255]);
                }
                img.put_pixel(x, y, p);
            }
        }
        img
    };

    let mut stitcher = Stitcher::new(StitchConfig::default());
    let mut locked_right = None;
    for scroll_y in [0u32, 80, 170, 270, 380, 500, 620, 740, 860, 980, 1100] {
        let _ = stitcher.feed(make_frame(scroll_y));
        let (_, fr) = stitcher.fixed_sidebars();
        if fr > 0 {
            if let Some(prev_fr) = locked_right {
                assert_eq!(fr, prev_fr, "right sidebar flapped from {prev_fr} to {fr}");
            }
            locked_right = Some(fr);
        } else {
            assert!(locked_right.is_none(), "right sidebar flapped back to 0");
        }
    }
    assert!(locked_right.is_some(), "expected right sidebar to lock");
}

#[test]
fn dense_git_graph_matches_true_shift_without_false_negative_or_rail_ties() {
    // GitKraken center-pane layout: wide dark left branch-label zone,
    // dense 16-lane vertical rails across center, and narrow commit text on right.
    let width = 800u32;
    let view_h = 500u32;
    let doc_h = 2600u32;
    let sticky_top = 48u32;
    let mut doc = RgbaImage::from_pixel(width, doc_h, image::Rgba([24, 26, 32, 255]));
    for y in 0..doc_h {
        let row = y / 34;
        for lane in 0..16u32 {
            let rx = 240 + lane * 20;
            let c = image::Rgba([
                70 + ((lane * 43) % 170) as u8,
                80 + ((lane * 79) % 160) as u8,
                120 + ((lane * 107) % 120) as u8,
                255,
            ]);
            for dx in 0..2 {
                doc.put_pixel(rx + dx, y, c);
            }
        }
        if row % 5 == 0 && y % 34 >= 10 && y % 34 < 22 {
            for x in 32..190u32 {
                let mut h = row
                    .wrapping_mul(2654435761)
                    .wrapping_add((x / 6).wrapping_mul(1597334677));
                h ^= h >> 15;
                h = h.wrapping_mul(2246822519);
                if (h >> 16) % 3 != 0 && x % 6 < 4 {
                    doc.put_pixel(x, y, image::Rgba([90, 140, 210, 255]));
                }
            }
        }
        if y % 34 >= 12 && y % 34 < 22 {
            let lane = (row.wrapping_mul(7) ^ (row >> 2)) % 16;
            let cx = 240 + lane * 20;
            for x in cx..580 {
                doc.put_pixel(
                    x,
                    y,
                    image::Rgba([
                        150 + ((row * 41) % 90) as u8,
                        120 + ((row * 67) % 100) as u8,
                        100 + ((row * 89) % 110) as u8,
                        255,
                    ]),
                );
            }
            for x in 600..780u32 {
                let mut h = row
                    .wrapping_mul(2246822519)
                    .wrapping_add((x / 6).wrapping_mul(3266489917));
                h ^= h >> 15;
                h = h.wrapping_mul(2246822519);
                if (h >> 16) % 2 == 0 && x % 6 < 4 {
                    doc.put_pixel(
                        x,
                        y,
                        image::Rgba([
                            150 + ((row * 31) % 90) as u8,
                            160 + ((row * 53) % 85) as u8,
                            210,
                            255,
                        ]),
                    );
                }
            }
        }
    }

    let mut stitcher = Stitcher::new(StitchConfig::default());
    // Include steady scrolls and a large 83% active-height jump (375 / 452 = 83%).
    for scroll_y in [0u32, 80, 160, 250, 625, 850, 1100, 1450, 1800, 2148] {
        let outcome = stitcher.feed(viewport_frame(&doc, scroll_y, view_h, sticky_top, 0, true, false));
        match outcome {
            FeedOutcome::Initial => {}
            FeedOutcome::Moved { dy } | FeedOutcome::Stitched { dy, .. } => {
                assert!(dy > 0, "unexpected negative dy={dy} at scroll_y={scroll_y}");
            }
            other => panic!("unexpected outcome at scroll_y={scroll_y}: {other:?}"),
        }
    }

    // A truly disjoint jump (no overlap) must still be rejected.
    let disjoint = stitcher.feed(viewport_frame(&doc, 0, view_h, sticky_top, 0, true, false));
    assert_eq!(disjoint, FeedOutcome::Warning(ScrollWarning::TooFast));

    let assembled = stitcher.assemble().unwrap().unwrap();
    assert_eq!(assembled.height(), doc_h + sticky_top);
}

#[test]
fn fixed_sidebars_place_bottom_chrome_at_bottom_and_fill_middle() {
    let width = 840u32;
    let view_h = 480u32;
    let doc_h = 1600u32;
    let left_w = 210u32;
    let right_w = 180u32;
    let rail_w = 40u32;
    let center_doc = make_document(width, doc_h);
    let rail_bg = image::Rgba([26, 28, 34, 255]);
    let left_bg = image::Rgba([38, 41, 49, 255]);
    let right_bg = image::Rgba([34, 37, 45, 255]);
    let divider = image::Rgba([72, 76, 88, 255]);

    let make_frame = |scroll_y: u32| -> RgbaImage {
        let mut img = viewport_frame(&center_doc, scroll_y, view_h, 0, 0, false, false);
        for y in 0..view_h {
            for x in 0..left_w {
                let mut p = if x < rail_w {
                    rail_bg
                } else if x == rail_w || x == left_w - 1 {
                    divider
                } else {
                    left_bg
                };
                if y < 140
                    && y % 28 >= 8
                    && y % 28 < 18
                    && (rail_w + 14..left_w - 16).contains(&x)
                    && x % 8 < 5
                {
                    p = image::Rgba([140, 175, 220, 255]);
                } else if (420..464).contains(&y)
                    && (10..left_w - 14).contains(&x)
                    && x % 10 < 6
                {
                    p = image::Rgba([200, 160, 90, 255]);
                }
                img.put_pixel(x, y, p);
            }
            let r0 = width - right_w;
            for x in r0..width {
                let mut p = if x == r0 { divider } else { right_bg };
                if y < 150
                    && y % 30 >= 8
                    && y % 30 < 18
                    && (r0 + 14..width - 14).contains(&x)
                    && x % 7 < 4
                {
                    p = image::Rgba([160, 200, 170, 255]);
                } else if (430..466).contains(&y)
                    && (r0 + 12..width - 12).contains(&x)
                    && x % 9 < 5
                {
                    p = image::Rgba([220, 120, 140, 255]);
                }
                img.put_pixel(x, y, p);
            }
        }
        img
    };

    let mut stitcher = Stitcher::new(StitchConfig::default());
    for scroll_y in [0u32, 90, 200, 340, 500, 680, 880, 1020, 1120] {
        let _ = stitcher.feed(make_frame(scroll_y));
    }

    let assembled = stitcher.assemble().unwrap().unwrap();
    let disk = stitcher
        .assemble_disk()
        .unwrap()
        .unwrap()
        .read_rows(0, doc_h)
        .unwrap();
    assert_eq!(assembled.as_raw(), disk.as_raw());
    assert_eq!(assembled.dimensions(), (width, doc_h));

    let top_frame = make_frame(0);
    let left_layout = stitcher.left_sidebar.as_ref().expect("left layout");
    let right_layout = stitcher.right_sidebar.as_ref().expect("right layout");
    assert_eq!(left_layout.top_h, 130);
    assert_eq!(left_layout.bottom_h, 60);
    assert_eq!(right_layout.top_h, 138);
    assert_eq!(right_layout.bottom_h, 50);

    // Top remains at top; middle preserves dual-pane fill + dividers; bottom chrome moves to bottom.
    for y in 0..left_layout.top_h {
        for x in 0..left_w {
            assert_eq!(assembled.get_pixel(x, y), top_frame.get_pixel(x, y));
        }
    }
    for y in left_layout.top_h..doc_h - left_layout.bottom_h {
        assert_eq!(*assembled.get_pixel(16, y), rail_bg, "y={y}");
        assert_eq!(*assembled.get_pixel(rail_w, y), divider, "y={y}");
        assert_eq!(*assembled.get_pixel(100, y), left_bg, "y={y}");
        assert_eq!(*assembled.get_pixel(left_w - 1, y), divider, "y={y}");
    }
    for i in 0..left_layout.bottom_h {
        let fy = view_h - left_layout.bottom_h + i;
        let ay = doc_h - left_layout.bottom_h + i;
        for x in 0..left_w {
            assert_eq!(assembled.get_pixel(x, ay), top_frame.get_pixel(x, fy));
        }
    }
    for y in right_layout.top_h..doc_h - right_layout.bottom_h {
        assert_eq!(*assembled.get_pixel(width - right_w, y), divider, "y={y}");
        assert_eq!(*assembled.get_pixel(width - 40, y), right_bg, "y={y}");
    }
    for i in 0..right_layout.bottom_h {
        let fy = view_h - right_layout.bottom_h + i;
        let ay = doc_h - right_layout.bottom_h + i;
        for x in width - right_w..width {
            assert_eq!(assembled.get_pixel(x, ay), top_frame.get_pixel(x, fy));
        }
    }
    let (paused, origin) = stitcher.annotation_frame().unwrap().unwrap();
    assert_eq!(
        paused,
        image::imageops::crop_imm(&assembled, 0, origin as u32, width, view_h).to_image()
    );
}

#[test]
fn fixed_sidebar_with_empty_bottom_keeps_top_and_extends_fill() {
    let width = 760u32;
    let view_h = 480u32;
    let doc_h = 1500u32;
    let left_w = 180u32;
    let left_bg = image::Rgba([34, 36, 44, 255]);
    let divider = image::Rgba([70, 74, 86, 255]);
    let center_doc = make_document(width, doc_h);

    let make_frame = |scroll_y: u32| -> RgbaImage {
        let mut img = viewport_frame(&center_doc, scroll_y, view_h, 0, 0, false, false);
        for y in 0..view_h {
            for x in 0..left_w {
                let mut p = if x == left_w - 1 { divider } else { left_bg };
                if y < 220
                    && y % 28 >= 8
                    && y % 28 < 18
                    && (14..left_w - 14).contains(&x)
                    && x % 8 < 5
                {
                    p = image::Rgba([150, 180, 220, 255]);
                }
                img.put_pixel(x, y, p);
            }
        }
        img
    };

    let mut stitcher = Stitcher::new(StitchConfig::default());
    for scroll_y in [0u32, 90, 200, 340, 500, 680, 860, 1020] {
        let _ = stitcher.feed(make_frame(scroll_y));
    }
    let assembled = stitcher.assemble().unwrap().unwrap();
    let (left_top_h, left_bottom_h) = stitcher
        .left_sidebar
        .as_ref()
        .map_or((0, 0), |s| (s.top_h, s.bottom_h));
    assert_eq!(left_bottom_h, 0);
    let top_frame = make_frame(0);
    for y in 0..left_top_h {
        for x in 0..left_w {
            assert_eq!(assembled.get_pixel(x, y), top_frame.get_pixel(x, y));
        }
    }
    for y in left_top_h..doc_h {
        assert_eq!(*assembled.get_pixel(40, y), left_bg, "y={y}");
        assert_eq!(*assembled.get_pixel(left_w - 1, y), divider, "y={y}");
    }
}

#[test]
fn right_sidebar_recovers_after_pre_scroll_change_and_cursor_hover() {
    let width = 960u32;
    let view_h = 480u32;
    let doc_h = 2400u32;
    let right_w = 240u32;
    let right_bg = image::Rgba([33, 35, 42, 255]);
    let divider = image::Rgba([72, 76, 88, 255]);
    let center_doc = make_document(width, doc_h);

    let draw_right = |img: &mut RgbaImage, variant: u32, hover_band: Option<u32>| {
        let r0 = width - right_w;
        for y in 0..view_h {
            for x in r0..width {
                let mut p = if x == r0 { divider } else { right_bg };
                if y < 180
                    && y % 30 >= 8
                    && y % 30 < 18
                    && (r0 + 16..width - 16).contains(&x)
                    && x % 8 < 5
                {
                    p = if variant == 0 {
                        image::Rgba([140, 190, 230, 255])
                    } else {
                        image::Rgba([225, 175, 110, 255])
                    };
                } else if (430..466).contains(&y)
                    && (r0 + 16..width - 16).contains(&x)
                    && x % 8 < 5
                {
                    p = image::Rgba([180, 210, 160, 255]);
                }
                if let Some(hy) = hover_band
                    && (hy..hy + 44).contains(&y)
                    && (r0 + 12..width - 12).contains(&x)
                {
                    p = image::Rgba([95, 105, 125, 255]);
                }
                img.put_pixel(x, y, p);
            }
        }
    };

    let mut stitcher = Stitcher::new(StitchConfig::default());
    // Frame 0: initial state before a user clicks a different commit & hovers.
    let mut frame0 = viewport_frame(&center_doc, 0, view_h, 0, 0, false, false);
    draw_right(&mut frame0, 0, None);
    assert!(matches!(stitcher.feed(frame0), FeedOutcome::Initial));

    // Frame 1 (idle): right sidebar switched to variant 1 and hovered before scrolling starts.
    let mut idle = viewport_frame(&center_doc, 0, view_h, 0, 0, false, false);
    draw_right(&mut idle, 1, Some(100));
    let _ = stitcher.feed(idle);

    // Next 2 scrolling frames have transient cursor hover across the right sidebar, then 12 clean scrolling frames.
    for (idx, scroll_y) in (80..=1880).step_by(120).enumerate() {
        let mut frame = viewport_frame(&center_doc, scroll_y as u32, view_h, 0, 0, false, false);
        let hover = (idx < 2).then_some(140 + (idx as u32) * 60);
        draw_right(&mut frame, 1, hover);
        let _ = stitcher.feed(frame);
    }

    let (_, fr) = stitcher.fixed_sidebars();
    assert!(
        fr >= right_w - 16 && fr <= right_w + 16,
        "expected right sidebar to recover and lock, got fr={fr}"
    );
    let assembled = stitcher.assemble().unwrap().unwrap();
    let right_layout = stitcher.right_sidebar.as_ref().expect("right layout");
    assert!(right_layout.bottom_h > 0);
    // Middle of the stitched right sidebar must stay uniformly filled, never repeating variant 1 items.
    for y in right_layout.top_h..assembled.height() - right_layout.bottom_h {
        assert_eq!(*assembled.get_pixel(width - 80, y), right_bg, "y={y}");
    }
}

#[test]
fn wide_retina_right_sidebar_locks_despite_one_fine_column_scrollbar_jitter() {
    let width = 2400u32;
    let view_h = 600u32;
    let doc_h = 2400u32;
    let right_w = 520u32;
    let right_bg = image::Rgba([33, 33, 33, 255]);
    let divider = image::Rgba([68, 68, 68, 255]);
    let center_doc = make_document(width, doc_h);

    let mut stitcher = Stitcher::new(StitchConfig::default().with_scale(2.0));
    for (idx, scroll_y) in (0..=1800).step_by(150).enumerate() {
        let mut frame = viewport_frame(&center_doc, scroll_y as u32, view_h, 0, 0, false, false);
        let r0 = width - right_w;
        for y in 0..view_h {
            for x in r0..width {
                let mut p = if x == r0 { divider } else { right_bg };
                if y < 260
                    && y % 34 >= 8
                    && y % 34 < 20
                    && (r0 + 24..width - 24).contains(&x)
                    && x % 10 < 6
                {
                    p = image::Rgba([190, 175, 120, 255]);
                }
                frame.put_pixel(x, y, p);
            }
            // Scrollbar thumb inside the right-sidebar edge jitters in width by 12 px across frames.
            let sb_w = if idx % 2 == 0 { 4 } else { 16 };
            if (60 + idx as u32 * 20..180 + idx as u32 * 20).contains(&y) {
                for x in r0 + 2..r0 + 2 + sb_w {
                    frame.put_pixel(x, y, image::Rgba([130, 130, 130, 255]));
                }
            }
        }
        let _ = stitcher.feed(frame);
    }

    let (_, fr) = stitcher.fixed_sidebars();
    assert!(
        fr >= right_w - 24 && fr <= right_w + 16,
        "expected wide right sidebar to lock despite scrollbar jitter, got fr={fr}"
    );
}

