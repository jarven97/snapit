use super::*;
use crate::controller::OcrFailure;
use crate::ocr_models::RapidOcrRecovery;

fn sample_blocks() -> Vec<TextBlock> {
    vec![
        TextBlock::new("hello world", TextBounds::new(10.0, 10.0, 110.0, 20.0)),
        TextBlock::new("second line", TextBounds::new(10.0, 50.0, 110.0, 20.0)),
        TextBlock::new("third line", TextBounds::new(10.0, 90.0, 100.0, 20.0)),
    ]
}

fn sample_output(blocks: Vec<TextBlock>, text: &str, engine: &'static str) -> OcrOutput {
    OcrOutput {
        blocks,
        text: text.to_string(),
        qr_codes: Vec::new(),
        engine,
    }
}

#[test]
fn drag_selects_character_range_within_and_across_lines() {
    let mut s = InlineOcrSession::default();
    let gen1 = s.start();
    assert!(s.finish(
        gen1,
        200,
        200,
        Ok(sample_output(
            sample_blocks(),
            "hello world\nsecond line\nthird line",
            "RapidOCRLite",
        )),
    ));
    assert_eq!(
        s.copy_text().as_deref(),
        Some("hello world\nsecond line\nthird line")
    );

    assert!(s.pointer_down(66.0, 20.0, 200.0, 200.0, false, false));
    assert!(s.pointer_move(120.0, 20.0, 200.0, 200.0, true));
    assert!(s.pointer_up());
    assert_eq!(s.selected_count(), 1);
    let copied = s.copy_text().unwrap();
    assert!(copied.contains("world"), "expected 'world' in {copied:?}");
    assert!(!copied.contains("hello"), "unexpected 'hello' in {copied:?}");

    assert!(s.pointer_down(66.0, 20.0, 200.0, 200.0, false, false));
    assert!(s.pointer_move(70.0, 60.0, 200.0, 200.0, true));
    assert!(s.pointer_up());
    assert_eq!(s.selected_count(), 2);
    let multi = s.copy_text().unwrap();
    assert!(multi.contains("world") && multi.contains("sec"), "got {multi:?}");
}

#[test]
fn double_click_selects_line_and_select_all_covers_everything() {
    let mut s = InlineOcrSession::default();
    let gen1 = s.start();
    assert!(s.finish(gen1, 200, 200, Ok(sample_output(sample_blocks(), "", "test"))));

    assert!(s.pointer_down(30.0, 60.0, 200.0, 200.0, false, false));
    assert!(s.pointer_up());
    assert!(s.pointer_down(30.0, 60.0, 200.0, 200.0, false, false));
    assert_eq!(s.copy_text().as_deref(), Some("second line"));

    assert!(s.select_all());
    assert_eq!(s.selected_count(), 3);
    assert_eq!(
        s.copy_text().as_deref(),
        Some("hello world\nsecond line\nthird line")
    );
}

#[test]
fn wrapped_paragraph_selection_merges_without_hard_newline() {
    let mut s = InlineOcrSession::default();
    let g = s.start();
    let blocks = vec![
        TextBlock::new(
            "这是一段自动换行的中文段落内容",
            TextBounds::new(10.0, 10.0, 180.0, 20.0),
        ),
        TextBlock::new(
            "继续在下一行展示。",
            TextBounds::new(10.0, 35.0, 120.0, 20.0),
        ),
    ];
    assert!(s.finish(g, 200, 100, Ok(sample_output(blocks, "", "test"))));
    assert!(s.select_all());
    assert_eq!(
        s.copy_text().as_deref(),
        Some("这是一段自动换行的中文段落内容继续在下一行展示。")
    );
}

#[test]
fn stale_generation_is_ignored_and_clear_resets() {
    let mut s = InlineOcrSession::default();
    let g1 = s.start();
    let g2 = s.start();
    assert!(!s.finish(g1, 100, 100, Ok(sample_output(sample_blocks(), "old", "test"))));
    assert!(s.needs_animation_tick());
    assert!(s.finish(g2, 100, 100, Ok(sample_output(sample_blocks(), "new", "test"))));
    assert!(s.needs_animation_tick());
    s.clear();
    assert!(!s.is_active());
    assert!(!s.needs_animation_tick());
    assert_eq!(s.copy_text(), None);
}

#[test]
fn qr_only_result_exposes_codes_and_hover_tracking() {
    let mut s = InlineOcrSession::default();
    let g = s.start();
    let qr_codes = vec![
        QrCode::new("https://example.com/1", TextBounds::new(90.0, 90.0, 20.0, 20.0)),
        QrCode::new("plain qr", TextBounds::new(140.0, 140.0, 40.0, 40.0)),
    ];
    assert!(s.finish(
        g,
        200,
        200,
        Ok(OcrOutput {
            blocks: Vec::new(),
            text: String::new(),
            qr_codes,
            engine: "Apple Vision",
        }),
    ));
    assert!(!s.qr_codes().is_empty());
    assert_eq!(s.qr_count(), 2);
    assert!(!s.has_text());
    assert_eq!(s.copy_text().as_deref(), Some("https://example.com/1\nplain qr"));

    assert_eq!(s.hovered_qr(), None);
    assert!(s.pointer_move(100.0, 100.0, 200.0, 200.0, false));
    assert_eq!(s.hovered_qr(), Some(0));
    // Stay on pill wider than QR rect.
    assert!(!s.pointer_move(75.0, 100.0, 200.0, 200.0, false));
    assert_eq!(s.hovered_qr(), Some(0));
    // Leave QR and pill.
    assert!(s.pointer_move(10.0, 10.0, 200.0, 200.0, false));
    assert_eq!(s.hovered_qr(), None);
}

#[test]
fn failed_result_preserves_recovery_and_qr_hover() {
    let mut s = InlineOcrSession::default();
    let g = s.start();
    assert!(s.finish(
        g,
        200,
        200,
        Err(OcrFailure {
            message: "engine failed".into(),
            recovery: Some(RapidOcrRecovery::SwitchAndDownload),
            qr_codes: vec![QrCode::new(
                "https://example.com",
                TextBounds::new(20.0, 20.0, 60.0, 60.0),
            )],
        }),
    ));
    assert!(s.is_failed());
    assert_eq!(s.failure_recovery(), Some(RapidOcrRecovery::SwitchAndDownload));
    assert!(s.pointer_move(50.0, 50.0, 200.0, 200.0, false));
    assert_eq!(s.hovered_qr(), Some(0));
    assert!(s.clear_hover());
    assert_eq!(s.hovered_qr(), None);
}
