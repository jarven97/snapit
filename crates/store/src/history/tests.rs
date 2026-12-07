use super::*;
use chrono::TimeDelta;

fn image(width: u32, height: u32) -> RgbaImage {
    RgbaImage::from_fn(width, height, |x, y| {
        image::Rgba([(x * 7) as u8, (y * 13) as u8, ((x + y) * 3) as u8, 255])
    })
}

fn add(history: &mut History, minutes: i64, limits: Limits) -> (String, Vec<HistoryEntry>) {
    let created = Utc::now() + TimeDelta::minutes(minutes);
    let entry = NewEntry::image(history.dir(), &image(64, 48), 2.0, None)
        .unwrap()
        .with_created_at(created);
    let id = entry.entry().id.clone();
    (id, history.insert(entry, limits).unwrap())
}

const UNLIMITED: Limits = Limits {
    max_items: usize::MAX,
    max_bytes: u64::MAX,
};

#[test]
fn entries_round_trip_through_index() {
    let dir = tempfile::tempdir().unwrap();
    let mut history = History::open(dir.path()).unwrap();
    let (first, _) = add(&mut history, 0, UNLIMITED);
    let (second, _) = add(&mut history, 1, UNLIMITED);
    history.set_ocr_text(&first, "hello".into()).unwrap();

    let reopened = History::open(dir.path()).unwrap();
    let ids: Vec<_> = reopened.entries().map(|entry| entry.id.clone()).collect();
    assert_eq!(ids, [second.clone(), first.clone()]);
    let entry = reopened.get(&first).unwrap();
    assert_eq!(entry.ocr_text.as_deref(), Some("hello"));
    assert_eq!((entry.width, entry.height), (64, 48));
    assert_eq!(entry.scale_factor, 2.0);
    assert!(reopened.file_path(entry).unwrap().exists());
    assert!(reopened.thumbnail_path(entry).unwrap().exists());
    assert!(entry.bytes > 0);
}

fn assert_unique_entry_paths(entries: &[(String, String, String)]) {
    let ids: std::collections::HashSet<_> = entries.iter().map(|entry| &entry.0).collect();
    let files: std::collections::HashSet<_> = entries.iter().map(|entry| &entry.1).collect();
    let thumbnails: std::collections::HashSet<_> =
        entries.iter().map(|entry| &entry.2).collect();
    assert_eq!(ids.len(), entries.len(), "duplicate ids: {entries:?}");
    assert_eq!(
        files.len(),
        entries.len(),
        "duplicate originals: {entries:?}"
    );
    assert_eq!(
        thumbnails.len(),
        entries.len(),
        "duplicate thumbnails: {entries:?}"
    );
}

#[test]
fn same_millisecond_image_and_hdr_entries_reserve_distinct_paths() {
    const COUNT: usize = 8;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let barrier = std::sync::Barrier::new(COUNT);
    let barrier = &barrier;
    let entries = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..COUNT)
            .map(|index| {
                scope.spawn(move || {
                    let reservation =
                        reserve_with_base(path, "20261124-120000-123", None, EntryKind::Png)
                            .unwrap();
                    let hdr = index % 2 == 0;
                    std::fs::write(reservation.path(), if hdr { b"hdr" } else { b"sdr" })
                        .unwrap();
                    let entry = NewEntry::finish(
                        path,
                        FinishSpec {
                            reservation,
                            kind: EntryKind::Png,
                            hdr,
                        },
                        &image(8, 8),
                        8,
                        8,
                        1.0,
                        None,
                    )
                    .unwrap()
                    .entry()
                    .clone();
                    // Keep every completed entry on disk until all tasks
                    // have finished, exposing any shared reservation.
                    barrier.wait();
                    (entry.id, entry.file, entry.thumbnail.unwrap())
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|handle| handle.join().unwrap())
            .collect::<Vec<_>>()
    });

    assert_unique_entry_paths(&entries);
    assert!(entries.iter().any(|entry| entry.0 == "20261124-120000-123"));
    for (id, file, thumbnail) in entries {
        assert_eq!(file, format!("{id}.png"));
        assert_eq!(thumbnail, format!("{id}.thumb.png"));
        let original = std::fs::read(dir.path().join(&file)).unwrap();
        assert!(matches!(original.as_slice(), b"hdr" | b"sdr"));
        let thumb = image::open(dir.path().join(&thumbnail)).unwrap();
        assert_eq!((thumb.width(), thumb.height()), (8, 8));
    }
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), COUNT * 2);
}

#[test]
fn repeated_base_after_completion_still_reserves_a_new_id() {
    let dir = tempfile::tempdir().unwrap();
    for expected in [
        "20261124-120000-123",
        "20261124-120000-123-1",
        "20261124-120000-123-2",
    ] {
        let reservation =
            reserve_with_base(dir.path(), "20261124-120000-123", None, EntryKind::Png).unwrap();
        std::fs::write(reservation.path(), b"sdr").unwrap();
        let entry = NewEntry::finish(
            dir.path(),
            FinishSpec {
                reservation,
                kind: EntryKind::Png,
                hdr: false,
            },
            &image(8, 8),
            8,
            8,
            1.0,
            None,
        )
        .unwrap();
        assert_eq!(entry.entry().id, expected);
    }
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 6);
}

#[test]
fn concurrent_imports_of_the_same_name_reserve_distinct_paths() {
    const COUNT: usize = 8;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let barrier = std::sync::Barrier::new(COUNT);
    let barrier = &barrier;
    let entries = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..COUNT)
            .map(|index| {
                scope.spawn(move || {
                    let reservation = reserve_with_base(
                        path,
                        "20261124-120000-123",
                        Some("clip.png"),
                        EntryKind::Png,
                    )
                    .unwrap();
                    std::fs::write(reservation.path(), index.to_string().as_bytes()).unwrap();
                    let entry = NewEntry::finish(
                        path,
                        FinishSpec {
                            reservation,
                            kind: EntryKind::Png,
                            hdr: false,
                        },
                        &image(8, 8),
                        8,
                        8,
                        1.0,
                        None,
                    )
                    .unwrap()
                    .entry()
                    .clone();
                    barrier.wait();
                    (entry.id, entry.file, entry.thumbnail.unwrap())
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|handle| handle.join().unwrap())
            .collect::<Vec<_>>()
    });

    assert_unique_entry_paths(&entries);
    assert_eq!(
        entries.iter().filter(|entry| entry.1 == "clip.png").count(),
        1
    );
    let mut payloads: Vec<_> = entries
        .iter()
        .map(|(_, file, _)| std::fs::read(dir.path().join(file)).unwrap())
        .collect();
    payloads.sort();
    assert_eq!(
        payloads,
        (0..COUNT)
            .map(|index| index.to_string().into_bytes())
            .collect::<Vec<_>>()
    );
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), COUNT * 2);
}

#[test]
fn imported_recording_keeps_its_clipboard_file_name() {
    let root = tempfile::tempdir().unwrap();
    let history_dir = root.path().join("history");
    let source_dir = root.path().join("save");
    std::fs::create_dir_all(&source_dir).unwrap();
    let source = source_dir.join("SnapIt 2026-11-24 10.30.00.123-42-1.mp4");
    std::fs::write(&source, b"recorded video").unwrap();
    let history = History::open(&history_dir).unwrap();

    let entry = NewEntry::file(&history_dir, &source, EntryKind::Mp4, &image(64, 48), 1.0)
        .unwrap()
        .entry()
        .clone();

    assert_eq!(entry.file, source.file_name().unwrap().to_str().unwrap());
    assert_eq!(
        std::fs::read(history.file_path(&entry).unwrap()).unwrap(),
        b"recorded video"
    );
}

#[test]
fn apng_and_still_png_imports_with_the_same_name_do_not_overwrite() {
    let root = tempfile::tempdir().unwrap();
    let history_dir = root.path().join("history");
    let first_source = root.path().join("still/clip.png");
    let second_source = root.path().join("animation/clip.png");
    std::fs::create_dir_all(first_source.parent().unwrap()).unwrap();
    std::fs::create_dir_all(second_source.parent().unwrap()).unwrap();
    std::fs::write(&first_source, b"still").unwrap();
    std::fs::write(&second_source, b"animation").unwrap();
    let history = History::open(&history_dir).unwrap();

    let still = NewEntry::file(
        &history_dir,
        &first_source,
        EntryKind::Png,
        &image(8, 8),
        1.0,
    )
    .unwrap()
    .entry()
    .clone();
    let animation = NewEntry::file(
        &history_dir,
        &second_source,
        EntryKind::Apng,
        &image(8, 8),
        1.0,
    )
    .unwrap()
    .entry()
    .clone();

    assert_eq!(still.file, "clip.png");
    assert_eq!(animation.file, "clip-2.png");
    assert!(animation.kind.is_media());
    assert_eq!(animation.kind.extension(), "png");
    assert_eq!(
        std::fs::read(history.file_path(&still).unwrap()).unwrap(),
        b"still"
    );
    assert_eq!(
        std::fs::read(history.file_path(&animation).unwrap()).unwrap(),
        b"animation"
    );
}

#[test]
fn imported_recordings_with_the_same_name_do_not_overwrite_each_other() {
    let root = tempfile::tempdir().unwrap();
    let history_dir = root.path().join("history");
    let first_source = root.path().join("first/clip.gif");
    let second_source = root.path().join("second/clip.gif");
    std::fs::create_dir_all(first_source.parent().unwrap()).unwrap();
    std::fs::create_dir_all(second_source.parent().unwrap()).unwrap();
    std::fs::write(&first_source, b"first").unwrap();
    std::fs::write(&second_source, b"second").unwrap();

    let first = NewEntry::file(
        &history_dir,
        &first_source,
        EntryKind::Gif,
        &image(8, 8),
        1.0,
    )
    .unwrap()
    .entry()
    .clone();
    let second = NewEntry::file(
        &history_dir,
        &second_source,
        EntryKind::Gif,
        &image(8, 8),
        1.0,
    )
    .unwrap()
    .entry()
    .clone();

    assert_eq!(first.file, "clip.gif");
    assert_eq!(second.file, "clip-2.gif");
    assert_eq!(
        std::fs::read(history_dir.join(&first.file)).unwrap(),
        b"first"
    );
    assert_eq!(
        std::fs::read(history_dir.join(&second.file)).unwrap(),
        b"second"
    );
}

#[test]
fn hdr_flag_round_trips_and_older_entries_default_to_sdr() {
    let dir = tempfile::tempdir().unwrap();
    let mut history = History::open(dir.path()).unwrap();
    let preview = image(64, 48);
    // Pretend HDR bytes; the store treats them as opaque and only records
    // the flag, so a short byte slice is enough for this persistence test.
    let hdr_entry =
        NewEntry::image_hdr(history.dir(), b"fake-hdr-png", &preview, 1.0, None).unwrap();
    let hdr_id = hdr_entry.entry().id.clone();
    history.insert(hdr_entry, UNLIMITED).unwrap();
    // A normal SDR entry alongside it.
    let (sdr_id, _) = add(&mut history, 1, UNLIMITED);

    let reopened = History::open(dir.path()).unwrap();
    assert!(reopened.get(&hdr_id).unwrap().hdr);
    assert!(!reopened.get(&sdr_id).unwrap().hdr);
    assert!(
        reopened
            .file_path(reopened.get(&hdr_id).unwrap())
            .unwrap()
            .exists()
    );

    // An index entry without the field (older build) reads as SDR.
    let mut index: Vec<serde_json::Value> =
        serde_json::from_slice(&std::fs::read(dir.path().join(INDEX_FILE)).unwrap()).unwrap();
    index[0].as_object_mut().unwrap().remove("hdr");
    std::fs::write(
        dir.path().join(INDEX_FILE),
        serde_json::to_vec(&index).unwrap(),
    )
    .unwrap();
    let reopened = History::open(dir.path()).unwrap();
    assert!(reopened.entries().all(|entry| !entry.hdr));
}

#[test]
fn an_index_with_extra_fields_still_reads() {
    let dir = tempfile::tempdir().unwrap();
    let mut history = History::open(dir.path()).unwrap();
    let (id, _) = add(&mut history, 0, UNLIMITED);
    let mut index: Vec<serde_json::Value> =
        serde_json::from_slice(&std::fs::read(dir.path().join(INDEX_FILE)).unwrap()).unwrap();
    // Older builds wrote a `poster` field; unknown keys must not break loading.
    index[0].as_object_mut().unwrap().insert(
        "poster".into(),
        serde_json::Value::String(format!("{id}.poster.png")),
    );
    std::fs::write(
        dir.path().join(INDEX_FILE),
        serde_json::to_vec(&index).unwrap(),
    )
    .unwrap();

    let reopened = History::open(dir.path()).unwrap();
    assert!(reopened.get(&id).is_some());
}

#[test]
fn an_unbounded_count_keeps_every_entry() {
    let dir = tempfile::tempdir().unwrap();
    let mut history = History::open(dir.path()).unwrap();
    let limits = Limits::new(usize::MAX, u64::MAX);
    for i in 0..20 {
        add(&mut history, i, limits);
    }
    assert_eq!(history.len(), 20);
}

#[test]
fn prunes_oldest_beyond_count() {
    let dir = tempfile::tempdir().unwrap();
    let mut history = History::open(dir.path()).unwrap();
    let limits = Limits::new(3, u64::MAX);
    let ids: Vec<_> = (0..5).map(|i| add(&mut history, i, limits).0).collect();

    assert_eq!(history.len(), 3);
    let kept: Vec<_> = history.entries().map(|entry| entry.id.clone()).collect();
    assert_eq!(kept, [ids[4].clone(), ids[3].clone(), ids[2].clone()]);
    for pruned in &ids[..2] {
        assert!(!dir.path().join(format!("{pruned}.png")).exists());
        assert!(!dir.path().join(format!("{pruned}.thumb.png")).exists());
    }
}

#[test]
fn prunes_oldest_beyond_total_size() {
    let dir = tempfile::tempdir().unwrap();
    let mut history = History::open(dir.path()).unwrap();
    let (first, _) = add(&mut history, 0, UNLIMITED);
    let one = history.get(&first).unwrap().bytes;
    add(&mut history, 1, UNLIMITED);
    add(&mut history, 2, UNLIMITED);

    let pruned = history
        .prune(Limits::new(usize::MAX, one * 2 + one / 2))
        .unwrap();
    assert_eq!(pruned.len(), 1);
    assert_eq!(pruned[0].id, first);
    assert_eq!(history.len(), 2);
    assert!(history.total_bytes() <= one * 2 + one / 2);
}

#[test]
fn newest_entry_survives_tiny_caps() {
    let dir = tempfile::tempdir().unwrap();
    let mut history = History::open(dir.path()).unwrap();
    add(&mut history, 0, UNLIMITED);
    let (newest, _) = add(&mut history, 1, Limits::new(1, 1));
    assert_eq!(history.len(), 1);
    assert_eq!(history.entries().next().unwrap().id, newest);
}

#[test]
fn remove_and_clear_delete_files() {
    let dir = tempfile::tempdir().unwrap();
    let mut history = History::open(dir.path()).unwrap();
    let (first, _) = add(&mut history, 0, UNLIMITED);
    add(&mut history, 1, UNLIMITED);

    let removed = history.remove(&first).unwrap().unwrap();
    assert!(!history.file_path(&removed).unwrap().exists());
    assert_eq!(history.len(), 1);

    history.clear().unwrap();
    assert!(history.is_empty());
    let leftovers: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.file_name() != INDEX_FILE)
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
    assert!(History::open(dir.path()).unwrap().is_empty());
}

#[test]
fn ordinary_names_resolve_but_traversing_names_are_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let history_dir = dir.path().join("history");
    let mut history = History::open(&history_dir).unwrap();
    let (id, _) = add(&mut history, 0, UNLIMITED);
    let entry = history.get(&id).unwrap().clone();
    let root = history_dir.canonicalize().unwrap();
    assert_eq!(history.file_path(&entry).unwrap(), root.join(&entry.file));
    assert_eq!(
        history.thumbnail_path(&entry).unwrap(),
        root.join(entry.thumbnail.as_deref().unwrap())
    );

    let mut nullable = serde_json::to_value(&entry).unwrap();
    nullable["thumbnail"] = serde_json::Value::Null;
    assert!(
        serde_json::from_value::<HistoryEntry>(nullable)
            .unwrap()
            .thumbnail
            .is_none()
    );

    let outside = dir.path().join("outside.png");
    std::fs::write(&outside, b"outside").unwrap();
    let unsafe_names = [
        "",
        ".",
        "..",
        "../outside.png",
        "nested/file.png",
        "nested\\file.png",
        "/absolute.png",
        "C:\\absolute.png",
        "C:/absolute.png",
    ];
    for name in unsafe_names {
        assert!(validate_file_name(name).is_err(), "accepted {name:?}");
        let mut value = serde_json::to_value(&entry).unwrap();
        value["file"] = name.into();
        assert!(
            serde_json::from_value::<HistoryEntry>(value).is_err(),
            "deserialized unsafe file name {name:?}"
        );

        let mut value = serde_json::to_value(&entry).unwrap();
        value["thumbnail"] = name.into();
        assert!(
            serde_json::from_value::<HistoryEntry>(value).is_err(),
            "deserialized unsafe thumbnail name {name:?}"
        );
    }

    let mut unsafe_entry = entry.clone();
    unsafe_entry.file = "../outside.png".into();
    unsafe_entry.thumbnail = Some(outside.to_string_lossy().into_owned());
    assert!(history.file_path(&unsafe_entry).is_err());
    assert!(history.thumbnail_path(&unsafe_entry).is_err());
    history.delete_files(&unsafe_entry);
    assert_eq!(std::fs::read(&outside).unwrap(), b"outside");

    // Loading an index containing an unsafe name rejects the corrupt index
    // instead of exposing a path outside the history directory.
    let mut value = serde_json::to_value(&entry).unwrap();
    value["file"] = "../outside.png".into();
    std::fs::write(
        history_dir.join(INDEX_FILE),
        serde_json::to_vec(&[value]).unwrap(),
    )
    .unwrap();
    assert!(History::open(&history_dir).unwrap().is_empty());
    assert_eq!(std::fs::read(&outside).unwrap(), b"outside");
}

#[cfg(unix)]
#[test]
fn symlink_escape_is_rejected_and_not_deleted() {
    let dir = tempfile::tempdir().unwrap();
    let history_dir = dir.path().join("history");
    let history = History::open(&history_dir).unwrap();
    let outside = dir.path().join("outside.png");
    std::fs::write(&outside, b"outside").unwrap();
    let link = history_dir.join("linked.png");
    std::os::unix::fs::symlink(&outside, &link).unwrap();

    let new_entry = NewEntry::image(history.dir(), &image(8, 8), 1.0, None).unwrap();
    let mut entry = new_entry.entry().clone();
    entry.file = "linked.png".into();
    entry.thumbnail = None;
    assert!(history.file_path(&entry).is_err());
    history.delete_files(&entry);
    assert_eq!(std::fs::read(&outside).unwrap(), b"outside");
    assert!(link.is_symlink());
}

#[test]
fn failed_saves_roll_back_memory_and_keep_indexed_files() {
    let dir = tempfile::tempdir().unwrap();
    let mut history = History::open(dir.path()).unwrap();
    let (first, _) = add(&mut history, 0, UNLIMITED);
    add(&mut history, 1, UNLIMITED);
    let pending = NewEntry::image(history.dir(), &image(64, 48), 2.0, None).unwrap();
    let pending_id = pending.entry().id.clone();
    let before: Vec<_> = history.entries().cloned().collect();
    let index_before = std::fs::read(dir.path().join(INDEX_FILE)).unwrap();
    let original_files: Vec<_> = before
        .iter()
        .flat_map(|entry| {
            [
                history.file_path(entry).unwrap(),
                history.thumbnail_path(entry).unwrap(),
            ]
        })
        .map(|path| {
            let bytes = std::fs::read(&path).unwrap();
            (path, bytes)
        })
        .collect();

    // Atomic writes use index.tmp; a directory there makes every save fail
    // without disturbing the existing index or capture files.
    std::fs::create_dir(dir.path().join("index.tmp")).unwrap();
    assert!(history.insert(pending, Limits::new(1, 1)).is_err());
    assert_eq!(history.entries().cloned().collect::<Vec<_>>(), before);
    assert!(history.prune(Limits::new(1, 1)).is_err());
    assert_eq!(history.entries().cloned().collect::<Vec<_>>(), before);
    assert!(history.remove(&first).is_err());
    assert_eq!(history.entries().cloned().collect::<Vec<_>>(), before);
    assert!(history.clear().is_err());
    assert_eq!(history.entries().cloned().collect::<Vec<_>>(), before);
    assert!(
        history
            .set_ocr_text(&first, "not persisted".into())
            .is_err()
    );
    assert_eq!(history.entries().cloned().collect::<Vec<_>>(), before);

    assert_eq!(
        std::fs::read(dir.path().join(INDEX_FILE)).unwrap(),
        index_before
    );
    for (path, bytes) in original_files {
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
    }
    // A failed insert removes its unindexed candidate, including the
    // thumbnail, and does not delete files targeted by the candidate prune.
    assert!(!dir.path().join(format!("{pending_id}.png")).exists());
    assert!(!dir.path().join(format!("{pending_id}.thumb.png")).exists());
}

#[cfg_attr(windows, allow(clippy::permissions_set_readonly_false))]
#[test]
fn permission_failure_cleans_the_candidate_and_preserves_indexed_files() {
    let dir = tempfile::tempdir().unwrap();
    let mut history = History::open(dir.path()).unwrap();
    let (first, _) = add(&mut history, 0, UNLIMITED);
    let pending = NewEntry::image(history.dir(), &image(64, 48), 2.0, None).unwrap();
    let candidate = pending.entry().clone();
    let before: Vec<_> = history.entries().cloned().collect();
    let index_before = std::fs::read(dir.path().join(INDEX_FILE)).unwrap();
    let old_file = history.file_path(history.get(&first).unwrap()).unwrap();
    let old_thumbnail = history
        .thumbnail_path(history.get(&first).unwrap())
        .unwrap();
    let old_file_bytes = std::fs::read(&old_file).unwrap();
    let old_thumbnail_bytes = std::fs::read(&old_thumbnail).unwrap();

    // Block only the index temporary file. The history directory remains
    // writable so the failed candidate can actually be cleaned up.
    let index_tmp = dir.path().join("index.tmp");
    std::fs::write(&index_tmp, b"blocked").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&index_tmp, std::fs::Permissions::from_mode(0o444)).unwrap();
    }
    #[cfg(windows)]
    {
        let mut permissions = std::fs::metadata(&index_tmp).unwrap().permissions();
        permissions.set_readonly(true);
        std::fs::set_permissions(&index_tmp, permissions).unwrap();
    }
    let writable = std::fs::OpenOptions::new().write(true).open(&index_tmp);
    if let Ok(probe) = writable {
        // Privileged test users bypass mode bits; do not report a
        // permission failure that the OS cannot produce for them.
        drop(probe);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&index_tmp, std::fs::Permissions::from_mode(0o644))
                .unwrap();
        }
        #[cfg(windows)]
        {
            let mut permissions = std::fs::metadata(&index_tmp).unwrap().permissions();
            permissions.set_readonly(false);
            std::fs::set_permissions(&index_tmp, permissions).unwrap();
        }
        std::fs::remove_file(&index_tmp).unwrap();
        history.delete_files(&candidate);
        return;
    }
    let result = history.insert(pending, Limits::new(1, 1));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&index_tmp, std::fs::Permissions::from_mode(0o644)).unwrap();
    }
    #[cfg(windows)]
    {
        let mut permissions = std::fs::metadata(&index_tmp).unwrap().permissions();
        permissions.set_readonly(false);
        std::fs::set_permissions(&index_tmp, permissions).unwrap();
    }

    assert!(result.is_err());
    assert_eq!(history.entries().cloned().collect::<Vec<_>>(), before);
    assert_eq!(
        std::fs::read(dir.path().join(INDEX_FILE)).unwrap(),
        index_before
    );
    assert_eq!(std::fs::read(&old_file).unwrap(), old_file_bytes);
    assert_eq!(std::fs::read(&old_thumbnail).unwrap(), old_thumbnail_bytes);
    assert!(!dir.path().join(&candidate.file).exists());
    assert!(!dir.path().join(candidate.thumbnail.unwrap()).exists());
}

#[test]
fn missing_files_are_dropped_on_open() {
    let dir = tempfile::tempdir().unwrap();
    let mut history = History::open(dir.path()).unwrap();
    let (first, _) = add(&mut history, 0, UNLIMITED);
    add(&mut history, 1, UNLIMITED);
    std::fs::remove_file(dir.path().join(format!("{first}.png"))).unwrap();

    let reopened = History::open(dir.path()).unwrap();
    assert_eq!(reopened.len(), 1);
    assert!(reopened.get(&first).is_none());
}

#[test]
fn tall_image_keeps_full_dimensions_and_crops_thumbnail() {
    let dir = tempfile::tempdir().unwrap();
    let mut history = History::open(dir.path()).unwrap();
    let tall = image(400, 4000);
    let entry = NewEntry::image(history.dir(), &tall, 2.0, None).unwrap();
    let meta = entry.entry().clone();
    history.insert(entry, UNLIMITED).unwrap();
    assert_eq!((meta.width, meta.height), (400, 4000));
    let thumb = image::open(history.thumbnail_path(&meta).unwrap()).unwrap();
    assert_eq!((thumb.width(), thumb.height()), (160, 320));
}
