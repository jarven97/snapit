//! On-demand download, SHA-256 verification, and atomic installation of
//! RapidOCRLite PP-OCRv6 models into [`snapit_ocr::rapidocr_models_dir`].

use std::fs;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use gpui_kit::{App, Global};
use snapit_ocr::{
    RapidOcrManifest, RapidOcrModelStatus, expected_rapidocr_manifest, rapidocr_model_status,
    rapidocr_models_dir, verify_rapidocr_dir_sha256,
};

use crate::controller::Controller;
use crate::updater;
#[cfg(any(target_os = "macos", target_os = "windows"))]
use crate::updater::http::{self, CancelToken};

const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(15 * 60);
const PROGRESS_INTERVAL: Duration = Duration::from_millis(200);
const MAX_ARCHIVE_BYTES: u64 = 128 * 1024 * 1024;

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
#[derive(Clone, Default)]
struct CancelToken;

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
impl CancelToken {
    fn cancel(&self) {}
}

pub enum DownloadPhase {
    Idle,
    Downloading {
        received: Arc<AtomicU64>,
        total: u64,
        cancel: CancelToken,
    },
    Failed(String),
}

pub struct OcrModelState {
    pub phase: DownloadPhase,
}

impl Default for OcrModelState {
    fn default() -> Self {
        Self {
            phase: DownloadPhase::Idle,
        }
    }
}

impl Global for OcrModelState {}

pub fn init(cx: &mut App) {
    cx.set_global(OcrModelState::default());
}

pub fn state(cx: &App) -> &OcrModelState {
    cx.global::<OcrModelState>()
}

pub fn current_status() -> RapidOcrModelStatus {
    rapidocr_model_status(rapidocr_models_dir())
}

/// Candidate download URLs for the RapidOCRLite model archive.
pub fn download_urls(manifest: &RapidOcrManifest) -> Vec<String> {
    if let Ok(explicit) = std::env::var("SNAPIT_RAPIDOCR_MODEL_URL")
        && !explicit.trim().is_empty()
    {
        return vec![explicit.trim().to_string()];
    }
    let Some(repo) = updater::repo() else {
        return Vec::new();
    };
    let archive = &manifest.archive_name;
    let tag = format!("v{}", updater::CURRENT_VERSION);
    vec![
        format!("https://github.com/{repo}/releases/download/{tag}/{archive}"),
        format!("https://github.com/{repo}/releases/latest/download/{archive}"),
    ]
}

pub fn cancel_download(cx: &mut App) {
    let state = cx.global_mut::<OcrModelState>();
    if let DownloadPhase::Downloading { cancel, .. } = &state.phase {
        cancel.cancel();
    }
    state.phase = DownloadPhase::Idle;
    cx.refresh_windows();
}

pub fn start_download(cx: &mut App) {
    if matches!(
        cx.global::<OcrModelState>().phase,
        DownloadPhase::Downloading { .. }
    ) {
        return;
    }

    let manifest = expected_rapidocr_manifest();
    let urls = download_urls(manifest);
    if urls.is_empty() {
        cx.global_mut::<OcrModelState>().phase =
            DownloadPhase::Failed("no download source configured".to_string());
        cx.refresh_windows();
        return;
    }

    let received = Arc::new(AtomicU64::new(0));
    let total = manifest.total_bytes();
    let cancel = CancelToken::default();
    cx.global_mut::<OcrModelState>().phase = DownloadPhase::Downloading {
        received: received.clone(),
        total,
        cancel: cancel.clone(),
    };
    cx.refresh_windows();

    let finished = Arc::new(AtomicBool::new(false));
    let poll_done = finished.clone();
    cx.spawn(async move |cx| {
        while !poll_done.load(Ordering::Relaxed) {
            cx.background_executor().timer(PROGRESS_INTERVAL).await;
            cx.update(|cx| cx.refresh_windows());
        }
    })
    .detach();

    let dest_dir = rapidocr_models_dir();
    cx.spawn(async move |cx| {
        let worker_cancel = cancel.clone();
        let worker_received = received.clone();
        let downloaded = cx
            .background_executor()
            .spawn(async move {
                download_and_extract(&urls, manifest, &dest_dir, &worker_received, &worker_cancel)
            })
            .await;

        finished.store(true, Ordering::Relaxed);
        cx.update(|cx| {
            match downloaded {
                Ok(()) => {
                    cx.global_mut::<OcrModelState>().phase = DownloadPhase::Idle;
                    Controller::global(cx)
                        .update(cx, |controller, _| controller.reset_ocr_engine());
                }
                Err(err) => {
                    let cancelled = err
                        .chain()
                        .any(|cause| cause.to_string().contains("cancelled"));
                    cx.global_mut::<OcrModelState>().phase = if cancelled {
                        DownloadPhase::Idle
                    } else {
                        log::error!("RapidOCRLite model download failed: {err:#}");
                        DownloadPhase::Failed(format!("{err:#}"))
                    };
                }
            }
            cx.refresh_windows();
        });
    })
    .detach();
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn download_and_extract(
    urls: &[String],
    manifest: &RapidOcrManifest,
    dest_dir: &Path,
    received: &AtomicU64,
    cancel: &CancelToken,
) -> Result<()> {
    let parent = dest_dir
        .parent()
        .context("RapidOCR models directory has no parent")?;
    fs::create_dir_all(parent)
        .with_context(|| format!("failed to create {}", parent.display()))?;

    let work_dir = parent.join(format!(
        ".rapidocr-download-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_millis()
    ));
    fs::create_dir_all(&work_dir)?;
    let result = (|| -> Result<()> {
        let archive_path = work_dir.join(&manifest.archive_name);
        let mut last_err = None;
        for url in urls {
            received.store(0, Ordering::Relaxed);
            let _ = fs::remove_file(&archive_path);
            match stream_to_file(url, &archive_path, received, cancel) {
                Ok(()) => {
                    last_err = None;
                    break;
                }
                Err(err) => {
                    if cancel.is_cancelled() {
                        bail!("download cancelled");
                    }
                    log::warn!("RapidOCRLite model download failed from {url}: {err:#}");
                    last_err = Some(err);
                }
            }
        }
        if let Some(err) = last_err {
            return Err(err);
        }

        let extracted = work_dir.join("extracted");
        fs::create_dir_all(&extracted)?;
        extract_zip(&archive_path, &extracted)?;

        verify_rapidocr_dir_sha256(&extracted, manifest)
            .context("downloaded RapidOCRLite model verification failed")?;

        let manifest_json = serde_json::to_string_pretty(manifest)?;
        fs::write(extracted.join("manifest.json"), format!("{manifest_json}\n"))?;

        swap_directory_atomic(&extracted, dest_dir)?;
        log::info!(
            "RapidOCRLite models ({} v{}) installed to {}",
            manifest.id,
            manifest.version,
            dest_dir.display()
        );
        Ok(())
    })();

    let _ = fs::remove_dir_all(&work_dir);
    result
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn download_and_extract(
    _urls: &[String],
    _manifest: &RapidOcrManifest,
    _dest_dir: &Path,
    _received: &AtomicU64,
    _cancel: &CancelToken,
) -> Result<()> {
    bail!("in-app model download is only supported on macOS and Windows")
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn stream_to_file(
    url: &str,
    dest: &Path,
    received: &AtomicU64,
    cancel: &CancelToken,
) -> Result<()> {
    if cancel.is_cancelled() {
        bail!("download cancelled");
    }
    let mut body = http::get(url, DOWNLOAD_TIMEOUT, MAX_ARCHIVE_BYTES, cancel)
        .with_context(|| format!("failed to request {url}"))?;
    let mut file = fs::File::create(dest)?;
    let mut buf = vec![0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        if cancel.is_cancelled() {
            bail!("download cancelled");
        }
        let n = body.read(&mut buf)?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n])?;
        total += n as u64;
        received.store(total, Ordering::Relaxed);
    }
    body.finish()?;
    file.sync_all()?;
    Ok(())
}

fn extract_zip(archive: &Path, dest: &Path) -> Result<()> {
    #[cfg(target_os = "macos")]
    let output = Command::new("/usr/bin/ditto")
        .args(["-x", "-k"])
        .arg(archive)
        .arg(dest)
        .output()
        .context("failed to run /usr/bin/ditto")?;

    #[cfg(target_os = "windows")]
    let output = updater::hidden_command("tar.exe")
        .arg("-xf")
        .arg(archive)
        .arg("-C")
        .arg(dest)
        .output()
        .context("failed to run tar.exe")?;

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let output = Command::new("unzip")
        .arg("-q")
        .arg(archive)
        .arg("-d")
        .arg(dest)
        .output()
        .context("failed to run unzip")?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("failed to extract {}: {}", archive.display(), stderr.trim());
    }
    Ok(())
}

/// Atomically replace `dest` with `staged`, restoring any previous directory if
/// the rename fails.
fn swap_directory_atomic(staged: &Path, dest: &Path) -> Result<()> {
    let backup: Option<PathBuf> = if dest.exists() {
        let backup = dest.with_file_name(format!(
            ".{}.previous-{}",
            dest.file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("rapidocr"),
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&backup);
        fs::rename(dest, &backup)
            .with_context(|| format!("failed to move previous {}", dest.display()))?;
        Some(backup)
    } else {
        None
    };

    if let Err(err) = fs::rename(staged, dest) {
        if let Some(backup) = backup {
            let _ = fs::rename(&backup, dest);
        }
        return Err(err).with_context(|| format!("failed to install {}", dest.display()));
    }

    if let Some(backup) = backup {
        let _ = fs::remove_dir_all(&backup);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swap_directory_atomic_replaces_existing_and_cleans_backup() {
        let root = std::env::temp_dir().join(format!(
            "snapit-ocr-swap-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        let dest = root.join("rapidocr");
        let staged = root.join("staged");
        fs::create_dir_all(&dest).unwrap();
        fs::create_dir_all(&staged).unwrap();
        fs::write(dest.join("marker.txt"), "old").unwrap();
        fs::write(staged.join("marker.txt"), "new").unwrap();

        swap_directory_atomic(&staged, &dest).unwrap();
        assert_eq!(fs::read_to_string(dest.join("marker.txt")).unwrap(), "new");
        assert!(!staged.exists());

        let _ = fs::remove_dir_all(&root);
    }
}
