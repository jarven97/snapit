use std::path::Path;
use sha2::{Digest as _, Sha256};

use super::*;

#[test]
fn compares_versions() {
    assert!(is_newer("0.2.0", "0.1.9"));
    assert!(is_newer("v1.0.0", "0.99.99"));
    assert!(is_newer("0.1.10", "0.1.9"));
    assert!(is_newer("1.0.0", "1.0.0-beta.2"));
    assert!(is_newer("1.0.0-beta.11", "1.0.0-beta.2"));
    assert!(is_newer("1.0.0-beta", "1.0.0-alpha.1"));
    assert!(is_newer("1.0.0-alpha.1", "1.0.0-alpha"));
    assert!(!is_newer("1.0.0", "1.0.0"));
    assert!(!is_newer("1.0.0+build.5", "1.0.0"));
    assert!(!is_newer("1.0.0-rc.1", "1.0.0"));
    assert!(!is_newer("0.9.9", "1.0.0"));
    assert!(!is_newer("1.0", "0.1.0"));
    assert!(!is_newer("1.0.0.1", "0.1.0"));
    assert!(!is_newer("1.0.0-", "0.1.0"));
    assert!(!is_newer("latest", "0.1.0"));
    assert!(!is_newer("1.0.0-../../outside", "0.1.0"));
    assert_eq!(parse_version("1.0.0-beta_1"), None);
    assert_eq!(parse_version("1.0.0-beta..1"), None);
    assert_eq!(
        parse_version("1.0.0-beta-1"),
        Some(([1, 0, 0], Some("beta-1")))
    );
    assert_eq!(
        parse_version("v1.2.3-rc.1+x"),
        Some(([1, 2, 3], Some("rc.1")))
    );
}

#[test]
fn platform_key_matches_release_assets() {
    let key = platform_key();
    let expected = if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        "macos-aarch64"
    } else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
        "macos-x86_64"
    } else if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        "windows-x86_64"
    } else if cfg!(all(target_os = "windows", target_arch = "aarch64")) {
        "windows-aarch64"
    } else {
        return;
    };
    assert_eq!(key, expected);
}

const MANIFEST: &str = r#"{
    "version": "v0.3.0",
    "notes": "Fixes\n- a bug",
    "pub_date": "2026-11-06T00:00:00Z",
    "assets": {
        "macos-aarch64": {"url": "https://example.com/a.zip", "sha256": "AB0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcd", "size": 10},
        "freebsd-x86_64": {"url": "ftp://example.com/a.zip", "sha256": "ab0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcd", "size": 10},
        "windows-x86_64": {"url": "https://example.com/a.zip", "sha256": "not-hex", "size": 10}
    }
}"#;

#[test]
fn parses_manifest_and_selects_assets() {
    let manifest = parse_manifest(MANIFEST).unwrap();
    assert_eq!(manifest.version, "v0.3.0");
    let asset = select_asset(&manifest, "macos-aarch64").unwrap();
    assert_eq!(
        (asset.url.as_str(), asset.size),
        ("https://example.com/a.zip", 10)
    );
    assert_eq!(select_asset(&manifest, "freebsd-x86_64"), None);
    assert_eq!(select_asset(&manifest, "windows-x86_64"), None);
    assert_eq!(select_asset(&manifest, "windows-aarch64"), None);

    let release =
        evaluate(parse_manifest(MANIFEST).unwrap(), "0.2.9", "macos-aarch64").unwrap();
    assert_eq!(
        (release.version.as_str(), release.notes.as_str()),
        ("0.3.0", "Fixes\n- a bug")
    );
    assert!(release.asset.is_some());
    assert!(
        evaluate(
            parse_manifest(MANIFEST).unwrap(),
            "0.2.9",
            "freebsd-aarch64"
        )
        .unwrap()
        .asset
        .is_none()
    );
    assert!(evaluate(parse_manifest(MANIFEST).unwrap(), "0.3.0", "macos-aarch64").is_none());

    assert!(parse_manifest(r#"{"version": "next"}"#).is_err());
    assert!(parse_manifest("<html>").is_err());
    let minimal = parse_manifest(r#"{"version": "1.0.0"}"#).unwrap();
    assert!(minimal.assets.is_empty() && minimal.notes.is_empty());
}

#[test]
fn picks_the_newest_release_with_a_manifest() {
    let entries: Vec<ReleaseEntry> = serde_json::from_str(
        r#"[
            {"tag_name": "v0.4.0", "html_url": "https://github.com/o/r/releases/tag/v0.4.0",
             "assets": [{"name": "app.zip", "browser_download_url": "https://x/0.4.0/app.zip"}]},
            {"tag_name": "v0.3.0", "html_url": "https://github.com/o/r/releases/tag/v0.3.0",
             "assets": [{"name": "latest.json", "browser_download_url": "https://x/0.3.0/latest.json"}]},
            {"tag_name": "v0.5.0", "html_url": "https://github.com/o/r/releases/tag/v0.5.0",
             "draft": true,
             "assets": [{"name": "latest.json", "browser_download_url": "https://x/0.5.0/latest.json"}]},
            {"tag_name": "nightly", "html_url": "https://github.com/o/r/releases/tag/nightly",
             "assets": [{"name": "latest.json", "browser_download_url": "https://x/n/latest.json"}]},
            {"tag_name": "v1.0.0-beta.2", "html_url": "https://github.com/o/r/releases/tag/v1.0.0-beta.2",
             "assets": [{"name": "latest.json", "browser_download_url": "https://x/beta/latest.json"}]}
        ]"#,
    )
    .unwrap();
    // The highest version wins even when it is a pre-release, which
    // `releases/latest` would never report.
    let source = newest_release(&entries).unwrap();
    assert_eq!(source.manifest_url, "https://x/beta/latest.json");
    assert_eq!(
        source.page_url,
        "https://github.com/o/r/releases/tag/v1.0.0-beta.2"
    );
    assert!(newest_release(&[]).is_none());
}

#[test]
fn falls_back_to_release_pages() {
    let feed = r#"<feed>
        <entry><link href="https://github.com/o/r/releases/tag/v0.3.0"/></entry>
        <entry><link href="https://github.com/o/r/releases/tag/v0.10.0"/></entry>
        <entry><link href="https://github.com/o/r/releases/tag/v0.10.0"/></entry>
        <entry><link href="https://github.com/other/repo/releases/tag/v99.0.0"/></entry>
        <entry><link href="https://github.com/o/r/releases/tag/nightly"/></entry>
        <entry><title>v9.9.9</title></entry>
    </feed>"#;
    let tags = atom_tags(feed, "o/r");
    assert_eq!(tags, vec!["v0.3.0", "v0.10.0"]);
    assert_eq!(newest_tag(&tags).map(String::as_str), Some("v0.10.0"));
    assert!(newest_tag(&[]).is_none());

    let relative = r#"<a href="/o/r/releases/download/v0.10.0/latest.json">latest.json</a>"#;
    assert_eq!(
        expanded_manifest_url(relative, "v0.10.0").as_deref(),
        Some("https://github.com/o/r/releases/download/v0.10.0/latest.json")
    );
    assert_eq!(expanded_manifest_url(relative, "v0.3.0"), None);
    let absolute = concat!(
        r#"<a href="https://github.com/o/r/releases/download/"#,
        r#"v0.10.0/latest.json">x</a>"#
    );
    assert_eq!(
        expanded_manifest_url(absolute, "v0.10.0").as_deref(),
        Some("https://github.com/o/r/releases/download/v0.10.0/latest.json")
    );
    // Anything else, such as a link to another host, is refused.
    let elsewhere = concat!(
        r#"<a href="https://evil.example/o/r/releases/download/"#,
        r#"v0.10.0/latest.json">x</a>"#
    );
    assert_eq!(expanded_manifest_url(elsewhere, "v0.10.0"), None);
}

#[test]
fn confirms_before_a_prerelease() {
    assert!(needs_confirm("0.1.0", "0.2.0-beta.1"));
    assert!(!needs_confirm("0.1.0", "0.2.0"));
    assert!(!needs_confirm("0.2.0-beta.1", "0.2.0-beta.2"));
    assert!(!needs_confirm("0.2.0-beta.1", "0.2.0"));
    assert!(is_pre("1.0.0-rc.1"));
    assert!(!is_pre("1.0.0"));
}

#[cfg(target_os = "macos")]
#[test]
fn prefers_the_disk_image_on_macos() {
    let sha = "ab0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcd";
    let both = parse_manifest(&format!(
        r#"{{"version": "0.3.0", "assets": {{
            "macos-aarch64": {{"url": "https://example.com/a.zip", "sha256": "{sha}", "size": 10}},
            "macos-aarch64-dmg": {{"url": "https://example.com/a.dmg", "sha256": "{sha}", "size": 20}}
        }}}}"#
    ))
    .unwrap();
    assert_eq!(select_asset(&both, "macos-aarch64").unwrap().size, 10);
    let asset = update_asset(&both, "macos-aarch64").unwrap();
    assert_eq!(
        (asset.url.as_str(), asset.size),
        ("https://example.com/a.dmg", 20)
    );

    // A release that only publishes the zip still updates.
    let only_zip = parse_manifest(&format!(
        r#"{{"version": "0.3.0", "assets": {{
            "macos-aarch64": {{"url": "https://example.com/a.zip", "sha256": "{sha}", "size": 10}}
        }}}}"#
    ))
    .unwrap();
    assert_eq!(
        update_asset(&only_zip, "macos-aarch64").unwrap().url,
        "https://example.com/a.zip"
    );
}

#[test]
fn verifies_size_and_checksum() {
    let digest = hex(&Sha256::digest(b"abc"));
    assert_eq!(
        digest,
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    let asset = Asset {
        url: String::new(),
        sha256: digest.to_uppercase(),
        size: 3,
    };
    assert!(verify(3, &digest, &asset).is_ok());
    assert!(verify(4, &digest, &asset).is_err());
    assert!(verify(3, &hex(&Sha256::digest(b"abd")), &asset).is_err());

    let dir = std::env::temp_dir().join(format!(
        "snapit-updater-verify-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&dir).unwrap();
    let package = dir.join("setup.exe");
    fs::write(&package, b"abc").unwrap();
    assert!(verify_file(&package, 3, &digest).is_ok());
    assert!(verify_file(&package, 4, &digest).is_err());
    assert!(verify_file(&package, 3, &"0".repeat(64)).is_err());
    fs::write(&package, b"abd").unwrap();
    assert!(verify_file(&package, 3, &digest).is_err());
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn detects_placeholder_repository() {
    assert_eq!(parse_repo("https://github.com/OWNER/SnapIt"), None);
    assert_eq!(
        parse_repo("https://github.com/jarven97/snapit"),
        Some("jarven97/snapit".into())
    );
    assert_eq!(
        parse_repo("https://github.com/a-b/c.d.git/"),
        Some("a-b/c.d".into())
    );
    assert_eq!(parse_repo("jarven97/snapit"), Some("jarven97/snapit".into()));
    assert_eq!(parse_repo("https://gitlab.com/a/b"), None);
    assert_eq!(parse_repo("https://github.com/a/b/tree/main"), None);
    assert_eq!(parse_repo(""), None);
    assert_eq!(
        repo().is_some(),
        !env!("CARGO_PKG_REPOSITORY").contains("/OWNER/")
            || option_env!("SNAPIT_UPDATE_REPO").is_some()
    );
}

#[test]
fn parses_update_helper_arguments() {
    assert_eq!(installer_args(["app"]), InstallerArgs::Normal);
    assert_eq!(
        installer_args(["app", "--other", "x"]),
        InstallerArgs::Normal
    );
    let setup = r"C:\Temp\setup.exe";
    let exe = r"C:\Program Files\SnapIt\SnapIt.exe";
    let sha = "00".repeat(32);
    assert_eq!(
        installer_args([
            "app",
            UPDATE_INSTALL_ARG,
            setup,
            exe,
            "42",
            sha.as_str(),
            "123"
        ]),
        InstallerArgs::Install {
            setup: PathBuf::from(setup),
            exe: PathBuf::from(exe),
            pid: 42,
            sha256: sha.clone(),
            size: 123,
        }
    );
    assert_eq!(
        installer_args(["app", UPDATE_INSTALL_ARG, setup, exe, "42", "bad", "123"]),
        InstallerArgs::Invalid
    );
    assert_eq!(
        installer_args(["app", UPDATE_INSTALL_ARG]),
        InstallerArgs::Invalid
    );
    assert_eq!(
        installer_args(["app", UPDATE_INSTALL_ARG, "setup", "exe"]),
        InstallerArgs::Invalid
    );
    assert_eq!(
        installer_args(["app", UPDATE_INSTALL_ARG, "setup", "exe", "nope"]),
        InstallerArgs::Invalid
    );
    assert_eq!(
        installer_args(["app", UPDATE_INSTALL_ARG, "setup", "exe", "1", "extra"]),
        InstallerArgs::Invalid
    );
}

#[test]
fn small_helpers() {
    assert_eq!(truncate_notes("abcdef", 3), "abc…");
    assert_eq!(truncate_notes("说明文字", 10), "说明文字");
    assert_eq!(truncate_notes("说明文字", 2), "说明…");
    assert!(due(None, 100));
    assert!(!due(Some(100), 100 + CHECK_INTERVAL_SECS - 1));
    assert!(due(Some(100), 100 + CHECK_INTERVAL_SECS));
    assert!(due(Some(200), 100));
    assert_eq!(
        url_file_name("https://x/y/SnapIt-1.0-macos.zip?a=b"),
        "SnapIt-1.0-macos.zip"
    );
    assert_eq!(url_file_name("https://x/y/../"), "update-package");
    assert_eq!(url_file_name("https://x/y/.."), "update-package");
    assert_eq!(url_file_name("https://x/y/."), "update-package");
    assert_eq!(
        with_suffix(Path::new("/a/b.exe"), ".old"),
        PathBuf::from("/a/b.exe.old")
    );
}

/// Downloads a package from a local release, by hand:
/// `SNAPIT_TEST_MANIFEST_URL=http://127.0.0.1:8765/latest.json
/// cargo test simulate_update -- --ignored`
#[cfg(target_os = "macos")]
#[test]
#[ignore]
fn simulate_update() {
    let url = std::env::var("SNAPIT_TEST_MANIFEST_URL").unwrap();
    let release = evaluate(
        fetch_manifest(&url).unwrap(),
        &std::env::var("SNAPIT_TEST_CURRENT").unwrap_or_else(|_| "0.0.1".to_string()),
        &platform_key(),
    )
    .expect("a newer release");
    let asset = release.asset.clone().expect("a package for this platform");

    let work = work_dir(&release.version).unwrap();
    let archive = work.join(url_file_name(&asset.url));
    let progress = AtomicU64::new(0);
    let cancel = http::CancelToken::default();
    cancel.cancel();
    let cancelled = download(&asset, &archive, &progress, &cancel).unwrap_err();
    assert!(cancelled.is::<Cancelled>() && !archive.exists());
    download(&asset, &archive, &progress, &http::CancelToken::default()).unwrap();
    assert_eq!(progress.load(Ordering::Relaxed), asset.size);
    assert_eq!(fs::read(&archive).unwrap().len() as u64, asset.size);

    // A package that does not match the manifest is refused, and the
    // rejected file is removed rather than left looking installable.
    let wrong = Asset {
        url: asset.url.clone(),
        sha256: "0".repeat(64),
        size: asset.size,
    };
    let rejected = work.join("rejected.dmg");
    let err =
        download(&wrong, &rejected, &progress, &http::CancelToken::default()).unwrap_err();
    eprintln!("mismatched package refused: {err:#}");
    assert!(!rejected.exists());
    let _ = fs::remove_dir_all(&work);
}

fn test_job(id: u64, cancel: http::CancelToken) -> Job {
    Job {
        id,
        downloaded: Arc::new(AtomicU64::new(0)),
        total: 0,
        cancel,
        phase: Phase::Downloading,
        archive: None,
        work: None,
        #[cfg(target_os = "windows")]
        expected_sha256: String::new(),
        #[cfg(target_os = "windows")]
        expected_size: 0,
    }
}

#[cfg(target_os = "macos")]
#[test]
fn choosing_a_folder_blocks_other_update_work() {
    let mut state = UpdateState::default();
    assert!(!state.busy());
    state.choosing_directory = true;
    assert!(state.busy());
    state.choosing_directory = false;
    assert!(!state.busy());
}

#[test]
fn only_the_current_uncancelled_job_can_publish_ready() {
    let cancel = http::CancelToken::default();
    let mut state = UpdateState {
        job: Some(test_job(1, cancel.clone())),
        ..UpdateState::default()
    };
    assert!(!state.can_publish_ready(2, &cancel));
    assert!(state.can_publish_ready(1, &cancel));
    cancel.cancel();
    assert!(!state.can_publish_ready(1, &cancel));
    state.job = None;
    assert!(!state.busy());
    assert!(!state.can_publish_ready(1, &cancel));
}

#[test]
fn work_directories_are_unique_and_owned_with_create_new() {
    let base = std::env::temp_dir().join(format!(
        "snapit-updater-work-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&base).unwrap();
    let barrier = Arc::new(std::sync::Barrier::new(2));
    let threads: Vec<_> = (0..2)
        .map(|index| {
            let base = base.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                create_work_dir_in(&base, "1.2.3-beta.1", std::process::id(), index).unwrap()
            })
        })
        .collect();
    let dirs: Vec<_> = threads
        .into_iter()
        .map(|thread| thread.join().unwrap())
        .collect();
    assert_ne!(dirs[0], dirs[1]);
    for (index, dir) in dirs.iter().enumerate() {
        assert_eq!(work_owner(dir), Some((std::process::id(), index as u64)));
        assert!(
            create_work_dir_in(&base, "1.2.3-beta.1", std::process::id(), index as u64)
                .is_err()
        );
        assert!(dir.is_dir(), "a losing creator must not remove the owner");
    }
    let first = work_dir("1.2.3").unwrap();
    let second = work_dir("1.2.3").unwrap();
    assert_ne!(first, second);
    fs::remove_dir_all(&first).unwrap();
    fs::remove_dir_all(&second).unwrap();
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn startup_cleanup_preserves_live_peers_and_removes_only_proven_stale_dirs() {
    let base = std::env::temp_dir().join(format!(
        "snapit-updater-cleanup-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&base).unwrap();
    let ours = create_work_dir_in(&base, "1.0.0", std::process::id(), 100).unwrap();
    let live = base.join(format!("snapit-update-1.0.0-{}-101", std::process::id()));
    let dead = base.join(format!("snapit-update-1.0.0-{}-102", u32::MAX));
    for dir in [&live, &dead] {
        fs::create_dir(dir).unwrap();
        let owner = if dir == &live {
            &format!("{} 101\n", std::process::id())
        } else {
            &format!("{} 102\n", u32::MAX)
        };
        fs::write(dir.join(WORK_OWNER_FILE), owner).unwrap();
    }
    let unrelated = base.join("snapit-update-unowned");
    fs::create_dir(&unrelated).unwrap();

    remove_stale_update_dirs_in(&base);

    assert!(
        !ours.exists(),
        "this instance's directories are provably ours"
    );
    assert!(live.exists(), "a live peer's directory must survive");
    assert!(!dead.exists(), "a provably dead owner's directory is stale");
    assert!(unrelated.exists());
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn staging_names_do_not_collide_across_jobs() {
    let target = Path::new("/tmp/SnapIt-1.0.0.dmg");
    assert_ne!(unique_staging(target), unique_staging(target));
}

#[test]
fn public_download_name_is_claimed_without_overwriting_a_peer() {
    let dir = std::env::temp_dir().join(format!(
        "snapit-updater-publish-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&dir).unwrap();
    let staging = dir.join("SnapIt-1.0.0.dmg.part");
    let target = dir.join("SnapIt-1.0.0.dmg");
    fs::write(&staging, b"new package").unwrap();
    claim_download_target(&staging, &target).unwrap();
    assert_eq!(fs::read(&target).unwrap(), b"new package");
    assert!(!staging.exists());

    fs::write(&staging, b"peer package").unwrap();
    let err = claim_download_target(&staging, &target).unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
    assert_eq!(fs::read(&target).unwrap(), b"new package");
    assert_eq!(fs::read(&staging).unwrap(), b"peer package");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn cancellation_terminates_a_blocked_curl_and_removes_staging() {
    use std::io::Write as _;
    use std::net::TcpListener;
    use std::sync::{Barrier, mpsc};

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/update.dmg", listener.local_addr().unwrap());
    let (started_tx, started_rx) = mpsc::channel();
    let release = Arc::new(Barrier::new(2));
    let server_release = release.clone();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 1024\r\n\r\nabc")
            .unwrap();
        stream.flush().unwrap();
        started_tx.send(()).unwrap();
        server_release.wait();
        let _ = stream.write_all(&[0; 1021]);
    });
    let dir =
        std::env::temp_dir().join(format!("snapit-updater-cancel-test-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let staging = dir.join("update.dmg");
    let asset = Asset {
        url,
        sha256: "0".repeat(64),
        size: 1024,
    };
    let cancel = http::CancelToken::default();
    let worker_cancel = cancel.clone();
    let worker_staging = staging.clone();
    let (result_tx, result_rx) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        result_tx
            .send(download(
                &asset,
                &worker_staging,
                &AtomicU64::new(0),
                &worker_cancel,
            ))
            .unwrap();
    });
    started_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    cancel.cancel();
    release.wait();
    let result = result_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    worker.join().unwrap();
    server.join().unwrap();
    assert!(result.unwrap_err().is::<Cancelled>());
    assert!(!staging.exists());
    fs::remove_dir_all(dir).unwrap();
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
#[test]
fn truncated_transfer_is_rejected_and_removes_staging() {
    use std::io::Write as _;
    use std::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/update.dmg", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 1024\r\n\r\nabc")
            .unwrap();
    });
    let dir = std::env::temp_dir().join(format!(
        "snapit-updater-truncated-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&dir).unwrap();
    let staging = dir.join("update.dmg");
    let asset = Asset {
        url,
        sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".into(),
        size: 3,
    };
    let err = download(
        &asset,
        &staging,
        &AtomicU64::new(0),
        &http::CancelToken::default(),
    )
    .unwrap_err();
    assert!(err.to_string().contains("curl"), "{err:#}");
    assert!(!staging.exists());
    server.join().unwrap();
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn replaces_binary_in_place() {
    let dir = std::env::temp_dir().join(format!("snapit-updater-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let (exe, new) = (dir.join("app"), dir.join("new-app"));
    fs::write(&exe, "old").unwrap();
    fs::write(&new, "new").unwrap();
    replace_binary(&new, &exe).unwrap();
    assert_eq!(fs::read_to_string(&exe).unwrap(), "new");
    assert!(!with_suffix(&exe, ".new").exists());
    assert!(is_writable(&dir));
    let found = find_entry(&dir, &|p: &Path| p.file_name().is_some_and(|n| n == "app"));
    assert_eq!(found, Some(exe));
    fs::remove_dir_all(&dir).unwrap();
}
