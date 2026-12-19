use super::*;
use super::scroll_annotate::annotation_auto_direction;


fn temp_dir(tag: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("snapit-controller-{tag}-{nanos}"));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn annotation_resumes_auto_scroll_stopped_by_control_interaction() {
    for direction in [ScrollDirection::Up, ScrollDirection::Down] {
        let snapshot = ScrollSnapshot {
            status: ScrollStatus::StoppedByUser,
            auto_direction: direction,
            ..ScrollSnapshot::default()
        };
        assert_eq!(
            annotation_auto_direction(&snapshot, Some(direction)),
            Some(direction)
        );
    }
}

#[test]
fn annotation_does_not_revive_cleared_paused_or_finished_auto_scroll() {
    let snapshot = ScrollSnapshot::default();
    assert_eq!(annotation_auto_direction(&snapshot, None), None);
    assert_eq!(
        annotation_auto_direction(
            &ScrollSnapshot {
                paused: true,
                ..ScrollSnapshot::default()
            },
            Some(ScrollDirection::Down),
        ),
        None
    );
    assert_eq!(
        annotation_auto_direction(
            &ScrollSnapshot {
                status: ScrollStatus::ReachedEnd,
                ..ScrollSnapshot::default()
            },
            Some(ScrollDirection::Down),
        ),
        None
    );
}

#[test]
fn annotation_uses_the_live_auto_scroll_direction() {
    let snapshot = ScrollSnapshot {
        auto_scrolling: true,
        auto_direction: ScrollDirection::Up,
        ..ScrollSnapshot::default()
    };
    assert_eq!(
        annotation_auto_direction(&snapshot, Some(ScrollDirection::Down)),
        Some(ScrollDirection::Up)
    );
}

#[test]
fn upward_stitching_moves_annotations_in_logical_coordinates_once() {
    let mut annotations = Layer::default();
    annotations.set_tool(crate::annotate::Tool::Line);
    annotations.pointer_down(10.0, 10.0);
    annotations.pointer_move(30.0, 10.0);
    annotations.pointer_up();
    let mut content_shift = 0;
    let mut reset_pending = false;

    Controller::sync_scroll_annotation_shapes(
        &mut annotations,
        &mut content_shift,
        &mut reset_pending,
        2.0,
        200,
    );
    Controller::sync_scroll_annotation_shapes(
        &mut annotations,
        &mut content_shift,
        &mut reset_pending,
        2.0,
        200,
    );
    assert_eq!(content_shift, 200);
    assert_eq!(
        annotations.committed()[0].extents(),
        (10.0, 110.0, 20.0, 0.0)
    );

    Controller::sync_scroll_annotation_shapes(
        &mut annotations,
        &mut content_shift,
        &mut reset_pending,
        2.0,
        260,
    );
    assert_eq!(
        annotations.committed()[0].extents(),
        (10.0, 140.0, 20.0, 0.0)
    );

    Controller::sync_scroll_annotation_shapes(
        &mut annotations,
        &mut content_shift,
        &mut reset_pending,
        2.0,
        200,
    );
    assert_eq!(
        annotations.committed()[0].extents(),
        (10.0, 110.0, 20.0, 0.0)
    );
}

#[test]
fn reset_ignores_stale_content_shifts_before_the_new_origin() {
    let mut annotations = Layer::default();
    annotations.set_tool(crate::annotate::Tool::Line);
    annotations.pointer_down(10.0, 10.0);
    annotations.pointer_move(30.0, 10.0);
    annotations.pointer_up();
    let mut content_shift = 400;
    let mut reset_pending = true;

    Controller::sync_scroll_annotation_shapes(
        &mut annotations,
        &mut content_shift,
        &mut reset_pending,
        1.0,
        900,
    );
    assert!(reset_pending);
    assert_eq!(content_shift, 400);
    assert_eq!(
        annotations.committed()[0].extents(),
        (10.0, 10.0, 20.0, 0.0)
    );

    Controller::sync_scroll_annotation_shapes(
        &mut annotations,
        &mut content_shift,
        &mut reset_pending,
        1.0,
        0,
    );
    assert!(!reset_pending);
    assert_eq!(content_shift, 0);
    assert_eq!(
        annotations.committed()[0].extents(),
        (10.0, 10.0, 20.0, 0.0)
    );
}

#[test]
fn cancel_releases_capture_busy_for_the_next_capture() {
    let mut controller = Controller::default();
    let first = controller.begin_busy(Busy::Capturing);
    assert!(controller.is_busy());

    controller.finish_selection_busy(Some(first));
    assert!(!controller.is_busy());

    let second = controller.begin_busy(Busy::Capturing);
    assert_ne!(first, second);
    assert!(controller.finish_busy(second));
    assert!(!controller.is_busy());
}

#[test]
fn pin_and_recognize_release_capture_busy_synchronously() {
    let mut controller = Controller::default();
    for _ in 0..2 {
        let capture = controller.begin_busy(Busy::Capturing);
        controller.finish_selection_busy(Some(capture));
        assert!(!controller.is_busy());
    }
}

#[test]
fn copy_export_holds_encoding_until_its_own_completion() {
    let mut controller = Controller::default();
    let capture = controller.begin_busy(Busy::Capturing);
    let copy = controller.begin_busy(Busy::Encoding);

    // Closing the selection must not release the copy that replaced it.
    controller.finish_selection_busy(Some(capture));
    assert_eq!(controller.busy, Some(Busy::Encoding));
    assert!(controller.is_busy());
    assert!(!controller.finish_busy(capture));
    assert!(controller.finish_busy(copy));
    assert!(!controller.is_busy());

    let next = controller.begin_busy(Busy::Capturing);
    assert!(controller.finish_busy(next));
}

#[test]
fn save_export_holds_encoding_until_its_own_completion() {
    let mut controller = Controller::default();
    let capture = controller.begin_busy(Busy::Capturing);
    let save = controller.begin_busy(Busy::Encoding);

    controller.finish_selection_busy(Some(capture));
    assert_eq!(controller.busy, Some(Busy::Encoding));
    assert!(controller.finish_busy(save));
    assert!(!controller.is_busy());

    let next = controller.begin_busy(Busy::Capturing);
    assert!(controller.finish_busy(next));
}

#[test]
fn stale_completion_cannot_release_a_new_capture() {
    let mut controller = Controller::default();
    let old_capture = controller.begin_busy(Busy::Capturing);
    let new_capture = controller.begin_busy(Busy::Capturing);

    // A delayed Cancel/failure from the old selection cannot clear the new
    // capture's busy state.
    controller.finish_selection_busy(Some(old_capture));
    assert!(!controller.finish_busy(old_capture));
    assert_eq!(controller.busy, Some(Busy::Capturing));
    assert_eq!(controller.busy_owner, Some(new_capture));
    assert!(controller.finish_busy(new_capture));
}

#[test]
fn stale_export_completion_cannot_release_a_newer_export() {
    let mut controller = Controller::default();
    let old_save = controller.begin_busy(Busy::Encoding);
    let new_copy = controller.begin_busy(Busy::Encoding);

    assert!(!controller.finish_busy(old_save));
    assert_eq!(controller.busy, Some(Busy::Encoding));
    assert_eq!(controller.busy_owner, Some(new_copy));
    assert!(controller.finish_busy(new_copy));
    assert!(!controller.is_busy());
}

#[test]
fn recording_handoff_detaches_the_selection_busy_owner() {
    let mut controller = Controller::default();
    let capture = controller.begin_busy(Busy::Capturing);
    controller.handoff_busy();
    controller.busy = Some(Busy::Capturing); // recording owns the phase now

    assert!(!controller.finish_busy(capture));
    assert_eq!(controller.busy, Some(Busy::Capturing));
}

#[test]
fn stale_copy_cannot_replace_or_delete_the_current_backing_file() {
    let dir = temp_dir("copy-owner");
    let old_path = dir.join("snapit-copy-old.png");
    let new_path = dir.join("snapit-copy-new.png");
    std::fs::write(&old_path, b"old").unwrap();
    std::fs::write(&new_path, b"new").unwrap();
    let mut controller = Controller::default();

    let previous = controller.next_copy_serial();
    assert!(
        controller
            .replace_clipboard_file(previous, old_path.clone())
            .is_none()
    );
    let old = controller.next_copy_serial();
    let new = controller.next_copy_serial();
    assert!(controller.copy_is_current(new));
    assert!(!controller.copy_is_current(old));
    assert!(controller.clear_clipboard_file(old).is_none());
    assert!(
        controller
            .replace_clipboard_file(old, dir.join("snapit-copy-stale.png"))
            .is_none()
    );
    assert_eq!(controller.clipboard_file, Some(old_path.clone()));
    assert!(old_path.exists());

    assert_eq!(
        controller.replace_clipboard_file(new, new_path.clone()),
        Some(old_path.clone())
    );
    clipboard::remove_clipboard_file(&old_path);
    assert!(!old_path.exists());
    assert_eq!(std::fs::read(&new_path).unwrap(), b"new");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn stale_copy_cleans_only_its_own_generated_file() {
    let dir = temp_dir("copy-cleanup");
    let stale_path = dir.join("snapit-copy-stale.png");
    let current_path = dir.join("snapit-copy-current.png");
    std::fs::write(&stale_path, b"stale").unwrap();
    std::fs::write(&current_path, b"current").unwrap();

    clipboard::remove_clipboard_file(&stale_path);
    clipboard::remove_clipboard_file(&stale_path); // missing is already clean
    assert!(!stale_path.exists());
    assert_eq!(std::fs::read(&current_path).unwrap(), b"current");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn shared_history_clipboard_clears_managed_temp_without_tracking_history_file() {
    let dir = temp_dir("shared-copy-owner");
    let temp_path = dir.join("snapit-copy-temp.png");
    let history_path = dir.join("history.png");
    std::fs::write(&temp_path, b"temp").unwrap();
    std::fs::write(&history_path, b"history").unwrap();
    let mut controller = Controller::default();

    let temp_serial = controller.next_copy_serial();
    assert!(
        controller
            .replace_clipboard_file(temp_serial, temp_path.clone())
            .is_none()
    );
    let shared_serial = controller.next_copy_serial();
    // Shared history files are never stored in `clipboard_file`; they only
    // clear any prior managed temp file.
    assert_eq!(
        controller.clear_clipboard_file(shared_serial),
        Some(temp_path.clone())
    );
    clipboard::remove_clipboard_file(&temp_path);
    assert!(controller.clipboard_file.is_none());
    assert!(!temp_path.exists());
    assert_eq!(std::fs::read(&history_path).unwrap(), b"history");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn out_of_order_ocr_completion_records_only_the_latest_attempt() {
    let mut controller = Controller::default();
    let old = controller.begin_ocr_attempt();
    let new = controller.begin_ocr_attempt();
    let mut history_entries = 0;

    // The newer worker finishes first; the older result then arrives late.
    for revision in [new, old, new] {
        if controller.accept_ocr_result(revision) {
            history_entries += 1;
        }
    }
    assert_eq!(history_entries, 1);
}

#[test]
fn publishing_a_recording_never_replaces_an_existing_file() {
    let dir = temp_dir("publish");
    let part = dir.join("recording.gif.part");
    let dest = dir.join("recording.gif");
    std::fs::write(&part, b"new recording").unwrap();
    std::fs::write(&dest, b"user file").unwrap();

    assert!(move_file(&part, &dest).is_err());
    assert_eq!(std::fs::read(&dest).unwrap(), b"user file");
    assert_eq!(std::fs::read(&part).unwrap(), b"new recording");

    std::fs::remove_file(&dest).unwrap();
    move_file(&part, &dest).unwrap();
    assert_eq!(std::fs::read(&dest).unwrap(), b"new recording");
    assert!(!part.exists());
    let _ = std::fs::remove_dir_all(dir);
}
