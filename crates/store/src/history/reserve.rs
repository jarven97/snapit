//! Atomic path reservation and safe path resolution for history entries.

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use chrono::Local;

use super::{EntryKind, HistoryEntry, validate_file_name};

/// Atomically owned history paths. The thumbnail placeholder reserves the id as
/// well as its path, so concurrent tasks cannot select either path after an
/// `exists` check. Failed construction removes both placeholders.
pub(super) struct Reservation {
    pub(super) id: String,
    pub(super) file: String,
    pub(super) thumbnail: String,
    pub(super) original_path: Option<PathBuf>,
    pub(super) thumbnail_path: PathBuf,
    pub(super) finished: bool,
}

impl Reservation {
    pub(super) fn path(&self) -> PathBuf {
        self.original_path.as_ref().unwrap().clone()
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        if !self.finished {
            for path in self
                .original_path
                .iter()
                .chain(std::iter::once(&self.thumbnail_path))
            {
                if let Err(err) = std::fs::remove_file(path)
                    && err.kind() != std::io::ErrorKind::NotFound
                {
                    log::warn!(
                        "failed to remove history placeholder {}: {err}",
                        path.display()
                    );
                }
            }
        }
    }
}

pub(super) fn reserve(dir: &Path, kind: EntryKind) -> Result<Reservation> {
    let base = Local::now().format("%Y%m%d-%H%M%S-%3f").to_string();
    reserve_with_base(dir, &base, None, kind)
}

pub(super) fn reserve_import(dir: &Path, source: &Path, kind: EntryKind) -> Result<Reservation> {
    let preferred = source
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| validate_file_name(name).is_ok());
    let base = Local::now().format("%Y%m%d-%H%M%S-%3f").to_string();
    reserve_with_base(dir, &base, preferred, kind)
}

/// `base` is injectable so tests can force identical millisecond names without
/// relying on sleeps or thread scheduling.
pub(super) fn reserve_with_base(
    dir: &Path,
    base: &str,
    preferred: Option<&str>,
    kind: EntryKind,
) -> Result<Reservation> {
    validate_file_name(base)?;
    std::fs::create_dir_all(dir).with_context(|| format!("failed to create {}", dir.display()))?;
    let (id, thumbnail_path) = reserve_id(dir, base, kind)?;
    let thumbnail = format!("{id}.thumb.png");
    let mut reservation = Reservation {
        id,
        file: String::new(),
        thumbnail,
        original_path: None,
        thumbnail_path,
        finished: false,
    };
    reservation.file = match preferred {
        Some(name) => reserve_file_name(dir, name)?,
        None => reserve_file_name(dir, &format!("{}.{}", reservation.id, kind.extension()))?,
    };
    reservation.original_path = Some(dir.join(&reservation.file));
    Ok(reservation)
}

fn reserve_id(dir: &Path, base: &str, kind: EntryKind) -> Result<(String, PathBuf)> {
    let mut id = base.to_string();
    let mut n = 1;
    loop {
        let thumbnail = dir.join(format!("{id}.thumb.png"));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&thumbnail)
        {
            Ok(_) => {}
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                id = format!("{base}-{n}");
                n += 1;
                continue;
            }
            Err(err) => {
                return Err(err)
                    .with_context(|| format!("failed to reserve history id in {}", dir.display()));
            }
        }
        // Older/incomplete entries may have an original but no thumbnail.
        if dir.join(format!("{id}.{}", kind.extension())).exists() {
            if let Err(err) = std::fs::remove_file(&thumbnail) {
                return Err(err)
                    .with_context(|| format!("failed to release {}", thumbnail.display()));
            }
            id = format!("{base}-{n}");
            n += 1;
            continue;
        }
        return Ok((id, thumbnail));
    }
}

fn reserve_file_name(dir: &Path, name: &str) -> Result<String> {
    validate_file_name(name)?;
    let path = Path::new(name);
    let stem = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or(name);
    let extension = path.extension().and_then(|extension| extension.to_str());
    let mut candidate = name.to_string();
    let mut n = 2;
    loop {
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(dir.join(&candidate))
        {
            Ok(_) => return Ok(candidate),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                candidate = match extension {
                    Some(extension) => format!("{stem}-{n}.{extension}"),
                    None => format!("{stem}-{n}"),
                };
                n += 1;
            }
            Err(err) => {
                return Err(err).with_context(|| {
                    format!(
                        "failed to reserve history file {}",
                        dir.join(name).display()
                    )
                });
            }
        }
    }
}

pub(super) fn file_size(path: &Path) -> u64 {
    std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0)
}

pub(super) fn validate_entry(entry: &HistoryEntry) -> Result<()> {
    validate_file_name(&entry.file)?;
    if let Some(thumbnail) = &entry.thumbnail {
        validate_file_name(thumbnail)?;
    }
    Ok(())
}

/// Resolve one indexed name without allowing `..`, absolute paths, separators,
/// or a symlink whose target escapes the history directory.
pub(super) fn resolve_path(dir: &Path, name: &str) -> Result<PathBuf> {
    validate_file_name(name)?;
    let root = dir
        .canonicalize()
        .with_context(|| format!("failed to resolve history directory {}", dir.display()))?;
    let candidate = root.join(name);
    match std::fs::symlink_metadata(&candidate) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            let resolved = candidate
                .canonicalize()
                .with_context(|| format!("failed to resolve {}", candidate.display()))?;
            if !resolved.starts_with(&root) {
                bail!(
                    "history path {} escapes {}",
                    resolved.display(),
                    root.display()
                );
            }
            // Keep the directory entry itself rather than the symlink target so
            // deleting an indexed symlink never deletes another history file.
            Ok(candidate)
        }
        Ok(_) => Ok(candidate),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(candidate),
        Err(err) => Err(err).with_context(|| format!("failed to resolve {}", candidate.display())),
    }
}

