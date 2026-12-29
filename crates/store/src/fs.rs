use std::{
    io::Write as _,
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
};

use anyhow::{Context as _, Result};

#[cfg(test)]
thread_local! {
    static FORCED_WRITE_ERROR: std::cell::RefCell<Option<std::path::PathBuf>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub(crate) struct FailWritesGuard {
    prev: Option<std::path::PathBuf>,
}

#[cfg(test)]
impl Drop for FailWritesGuard {
    fn drop(&mut self) {
        FORCED_WRITE_ERROR.with(|slot| *slot.borrow_mut() = self.prev.take());
    }
}

/// Test helper that forces [`write_atomic`] to fail with `PermissionDenied` for `path`
/// on the current thread while keeping the parent directory writable for rollback checks.
#[cfg(test)]
pub(crate) fn fail_writes_to(path: impl Into<std::path::PathBuf>) -> FailWritesGuard {
    let prev = FORCED_WRITE_ERROR.with(|slot| slot.borrow_mut().replace(path.into()));
    FailWritesGuard { prev }
}

/// Write via a unique sibling temp file and rename, so concurrent writers
/// never clobber each other and readers never see a torn file.
pub(crate) fn write_atomic(path: &Path, contents: &[u8]) -> Result<()> {
    #[cfg(test)]
    if FORCED_WRITE_ERROR.with(|slot| slot.borrow().as_deref() == Some(path)) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "simulated atomic write failure",
        ))
        .with_context(|| format!("failed to write {}", path.display()));
    }
    static SEQ: AtomicU64 = AtomicU64::new(0);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_string());
    let tmp = path.with_file_name(format!(
        ".{name}.{}.{}.tmp",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(0o600);
    }
    let mut file = opts
        .open(&tmp)
        .with_context(|| format!("failed to create {}", tmp.display()))?;
    if let Err(err) = file.write_all(contents).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = std::fs::remove_file(&tmp);
        return Err(err).with_context(|| format!("failed to write {}", tmp.display()));
    }
    drop(file);
    if let Err(err) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err).with_context(|| format!("failed to write {}", path.display()));
    }
    Ok(())
}
