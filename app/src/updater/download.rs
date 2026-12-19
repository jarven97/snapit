//! Manifest fetching, streaming package download, and SHA-256 verification.

use std::fmt;
use std::fs;
use std::io::{Read as _, Write as _};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

#[cfg(any(target_os = "windows", test))]
use anyhow::Context as _;
use anyhow::Result;
use sha2::{Digest as _, Sha256};

use super::http;
use super::manifest::{Asset, Manifest, parse_manifest};
use super::{
    DOWNLOAD_TIMEOUT, Localize as _, MANIFEST_TIMEOUT, MAX_MANIFEST_BYTES, UpdateError,
};

pub(super) fn fetch_manifest(url: &str) -> Result<Manifest> {
    log::info!("updater: fetching manifest from {url}");
    let cancel = http::CancelToken::default();
    let mut body = http::get(url, MANIFEST_TIMEOUT, MAX_MANIFEST_BYTES, &cancel)
        .localize("update.error.network")?;
    let mut text = String::new();
    body.read_to_string(&mut text)
        .localize("update.error.network")?;
    body.finish().localize("update.error.network")?;
    parse_manifest(&text)
}

/// The download was cancelled by the user; not shown as an error.
#[derive(Debug)]
pub(super) struct Cancelled;

impl fmt::Display for Cancelled {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("cancelled")
    }
}

impl std::error::Error for Cancelled {}

pub(super) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Check a downloaded archive against the manifest.
pub(super) fn verify(size: u64, sha256: &str, asset: &Asset) -> Result<()> {
    verify_values(size, sha256, asset.size, &asset.sha256)
}

pub(super) fn verify_values(size: u64, sha256: &str, expected_size: u64, expected_sha256: &str) -> Result<()> {
    if size != expected_size {
        let detail = format!("size {size}, expected {expected_size}");
        log::warn!("updater: checksum verification failed ({detail})");
        return Err(UpdateError::new("update.error.checksum")
            .detail(detail)
            .into());
    }
    if !sha256.eq_ignore_ascii_case(expected_sha256) {
        let detail = format!("sha256 {sha256}, expected {expected_sha256}");
        log::warn!("updater: checksum verification failed ({detail})");
        return Err(UpdateError::new("update.error.checksum")
            .detail(detail)
            .into());
    }
    Ok(())
}

#[cfg(test)]
pub(super) fn verify_file(path: &Path, expected_size: u64, expected_sha256: &str) -> Result<()> {
    let file =
        fs::File::open(path).with_context(|| format!("failed to open {}", path.display()))?;
    verify_open_file(file, expected_size, expected_sha256).map(|_| ())
}

#[cfg(any(target_os = "windows", test))]
pub(super) fn verify_open_file(
    mut file: fs::File,
    expected_size: u64,
    expected_sha256: &str,
) -> Result<fs::File> {
    let size = file.metadata()?.len();
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    verify_values(
        size,
        &hex(&hasher.finalize()),
        expected_size,
        expected_sha256,
    )?;
    std::io::Seek::seek(&mut file, std::io::SeekFrom::Start(0))?;
    Ok(file)
}

#[cfg(target_os = "windows")]
pub(super) fn verify_and_lock(path: &Path, expected_size: u64, expected_sha256: &str) -> Result<fs::File> {
    use std::os::windows::fs::OpenOptionsExt as _;
    // Keep the verified object open without write/delete sharing until UAC has
    // created the installer process; reopening by path after hashing is a TOCTOU.
    let file = fs::OpenOptions::new()
        .read(true)
        .share_mode(0x0000_0001)
        .open(path)
        .with_context(|| format!("failed to lock {}", path.display()))?;
    verify_open_file(file, expected_size, expected_sha256)
}

pub(super) fn check_cancel(cancel: &http::CancelToken) -> Result<()> {
    if cancel.is_cancelled() {
        Err(Cancelled.into())
    } else {
        Ok(())
    }
}

/// Download `asset` to `dest`, counting bytes in `progress`, then verify it.
/// `dest` must be a newly reserved staging path owned by this job.
pub(super) fn download(
    asset: &Asset,
    dest: &Path,
    progress: &AtomicU64,
    cancel: &http::CancelToken,
) -> Result<()> {
    let mut created = false;
    log::info!(
        "updater: downloading {} ({} bytes) -> {}",
        asset.url,
        asset.size,
        dest.display()
    );
    let result = (|| -> Result<()> {
        check_cancel(cancel)?;
        let mut body = http::get(&asset.url, DOWNLOAD_TIMEOUT, asset.size, cancel)
            .localize("update.error.download")?;
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(dest)
            .localize("update.error.download")?;
        created = true;
        let mut hasher = Sha256::new();
        let mut buf = vec![0; 64 * 1024];
        let mut size = 0;
        loop {
            check_cancel(cancel)?;
            let n = body.read(&mut buf).map_err(|err| -> anyhow::Error {
                if cancel.is_cancelled() {
                    Cancelled.into()
                } else {
                    UpdateError::new("update.error.download").detail(err).into()
                }
            })?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
            file.write_all(&buf[..n])
                .localize("update.error.download")?;
            size += n as u64;
            progress.store(size, Ordering::Relaxed);
        }
        // EOF alone is not success: curl may still be reporting a truncated
        // transfer, and cancellation can land while finish is waiting for it.
        check_cancel(cancel)?;
        body.finish().map_err(|err| -> anyhow::Error {
            if cancel.is_cancelled() {
                Cancelled.into()
            } else {
                UpdateError::new("update.error.download").detail(err).into()
            }
        })?;
        file.sync_all().localize("update.error.download")?;
        drop(file);
        check_cancel(cancel)?;
        verify(size, &hex(&hasher.finalize()), asset)?;
        log::info!("updater: verified download ({size} bytes) at {}", dest.display());
        check_cancel(cancel)
    })();
    if result.is_err() && created {
        let _ = fs::remove_file(dest);
    }
    result
}

