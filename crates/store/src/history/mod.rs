use std::path::{Component, Path, PathBuf};
use std::time::Instant;

use anyhow::{Context as _, Result, bail};
use chrono::{DateTime, Utc};
use image::RgbaImage;
use serde::{Deserialize, Deserializer, Serialize, de::Error as _};

use crate::fs::write_atomic;

mod reserve;
use reserve::*;

const INDEX_FILE: &str = "index.json";
const THUMBNAIL_SIZE: u32 = 320;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EntryKind {
    Png,
    Gif,
    Apng,
    Mp4,
}

impl EntryKind {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Png | Self::Apng => "png",
            Self::Gif => "gif",
            Self::Mp4 => "mp4",
        }
    }

    /// Whether the entry needs a still thumbnail instead of a full decode.
    pub fn is_media(self) -> bool {
        matches!(self, Self::Gif | Self::Apng | Self::Mp4)
    }
}

fn validate_file_name(name: &str) -> Result<()> {
    if name.is_empty() || name == "." || name == ".." {
        bail!("history file name must not be empty, . or ..");
    }
    // Backslash is not a separator on Unix, but rejecting it on every platform
    // keeps an index portable and prevents Windows paths from slipping through.
    if name.contains('/') || name.contains('\\') {
        bail!("history file name must not contain path separators: {name:?}");
    }
    let path = Path::new(name);
    if path.is_absolute()
        || path.components().count() != 1
        || !matches!(path.components().next(), Some(Component::Normal(_)))
    {
        bail!("history file name must be one ordinary path component: {name:?}");
    }
    Ok(())
}

fn deserialize_file_name<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    let name = String::deserialize(deserializer)?;
    validate_file_name(&name).map_err(D::Error::custom)?;
    Ok(name)
}

fn deserialize_optional_file_name<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    let name = Option::<String>::deserialize(deserializer)?;
    if let Some(name) = &name {
        validate_file_name(name).map_err(D::Error::custom)?;
    }
    Ok(name)
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct HistoryEntry {
    pub id: String,
    pub kind: EntryKind,
    pub created_at: DateTime<Utc>,
    /// Ordinary file name inside the history directory, never a path.
    #[serde(deserialize_with = "deserialize_file_name")]
    pub file: String,
    #[serde(default, deserialize_with = "deserialize_optional_file_name")]
    pub thumbnail: Option<String>,
    pub width: u32,
    pub height: u32,
    /// Size of the file plus its thumbnail.
    pub bytes: u64,
    /// Physical pixels per logical pixel at capture time.
    #[serde(default = "default_scale")]
    pub scale_factor: f32,
    #[serde(default)]
    pub ocr_text: Option<String>,
    /// `file` holds a 16-bit BT.2020/PQ PNG (cICP 9,16,0,1), not an 8-bit
    /// sRGB one. The thumbnail stays 8-bit SDR for the UI and pin preview.
    #[serde(default)]
    pub hdr: bool,
}

fn default_scale() -> f32 {
    1.0
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub max_items: usize,
    pub max_bytes: u64,
}

impl Limits {
    pub fn new(max_items: usize, max_bytes: u64) -> Self {
        Self {
            max_items: max_items.max(1),
            max_bytes: max_bytes.max(1),
        }
    }
}

/// Files written to the history directory but not yet indexed. Building one is
/// blocking I/O; call it off the UI thread and then [`History::insert`] it.
#[derive(Debug)]
pub struct NewEntry(HistoryEntry);

/// Metadata for the original file backing a new entry, shared by the three
/// constructors so `finish` stays a small function.
struct FinishSpec {
    reservation: Reservation,
    kind: EntryKind,
    hdr: bool,
}

impl NewEntry {
    pub fn image(
        dir: &Path,
        image: &RgbaImage,
        scale_factor: f32,
        ocr_text: Option<String>,
    ) -> Result<Self> {
        Self::image_from_png(
            dir,
            image.width(),
            image.height(),
            |path| {
                image
                    .save_with_format(path, image::ImageFormat::Png)
                    .with_context(|| format!("failed to write {}", path.display()))
            },
            image,
            scale_factor,
            ocr_text,
        )
    }

    pub fn image_from_png(
        dir: &Path,
        width: u32,
        height: u32,
        write: impl FnOnce(&Path) -> Result<()>,
        preview: &RgbaImage,
        scale_factor: f32,
        ocr_text: Option<String>,
    ) -> Result<Self> {
        let reservation = reserve(dir, EntryKind::Png)?;
        let writing = Instant::now();
        let path = reservation.path();
        write(&path)?;
        let written = writing.elapsed();
        let previewing = Instant::now();
        let spec = FinishSpec {
            reservation,
            kind: EntryKind::Png,
            hdr: false,
        };
        let entry = Self::finish(dir, spec, preview, width, height, scale_factor, ocr_text)?;
        log::info!(
            target: "timing",
            "history: image write {:.1} ms, thumbnail {:.1} ms",
            written.as_secs_f64() * 1e3,
            previewing.elapsed().as_secs_f64() * 1e3
        );
        Ok(entry)
    }

    /// Store a 16-bit BT.2020/PQ PNG (already encoded by the capture crate) as
    /// the original file, keeping an 8-bit SDR `preview` for the UI thumbnail
    /// and pin window. `store` deliberately takes encoded bytes so it does not
    /// depend on the capture crate or on HDR colour math.
    pub fn image_hdr(
        dir: &Path,
        png_bytes: &[u8],
        preview: &RgbaImage,
        scale_factor: f32,
        ocr_text: Option<String>,
    ) -> Result<Self> {
        let reservation = reserve(dir, EntryKind::Png)?;
        let writing = Instant::now();
        std::fs::write(reservation.path(), png_bytes)
            .with_context(|| format!("failed to write {}", reservation.file))?;
        let written = writing.elapsed();
        let previewing = Instant::now();
        let spec = FinishSpec {
            reservation,
            kind: EntryKind::Png,
            hdr: true,
        };
        let entry = Self::finish(
            dir,
            spec,
            preview,
            preview.width(),
            preview.height(),
            scale_factor,
            ocr_text,
        )?;
        log::info!(
            target: "timing",
            "history: HDR PNG write {:.1} ms, thumbnail {:.1} ms",
            written.as_secs_f64() * 1e3,
            previewing.elapsed().as_secs_f64() * 1e3
        );
        Ok(entry)
    }

    /// Copy an existing file into history, preserving its name unless it collides.
    pub fn file(
        dir: &Path,
        source: &Path,
        kind: EntryKind,
        preview: &RgbaImage,
        scale_factor: f32,
    ) -> Result<Self> {
        let reservation = reserve_import(dir, source, kind)?;
        let copying = Instant::now();
        let destination = reservation.path();
        let mut source_file = std::fs::File::open(source)
            .with_context(|| format!("failed to open {}", source.display()))?;
        (|| -> Result<()> {
            // Reservation created the destination; reopen it without create_new
            // so another writer can never claim the path after the check.
            let mut destination_file = std::fs::OpenOptions::new()
                .write(true)
                .truncate(true)
                .open(&destination)
                .with_context(|| format!("failed to open {}", destination.display()))?;
            if let Err(err) = std::io::copy(&mut source_file, &mut destination_file) {
                return Err(err).with_context(|| format!("failed to copy {}", source.display()));
            }
            Ok(())
        })()?;
        let copied = copying.elapsed();
        let previewing = Instant::now();
        let spec = FinishSpec {
            reservation,
            kind,
            hdr: false,
        };
        let entry = Self::finish(
            dir,
            spec,
            preview,
            preview.width(),
            preview.height(),
            scale_factor,
            None,
        )?;
        log::info!(
            target: "timing",
            "history: copy {:.1} ms, thumbnail {:.1} ms",
            copied.as_secs_f64() * 1e3,
            previewing.elapsed().as_secs_f64() * 1e3
        );
        Ok(entry)
    }

    fn finish(
        dir: &Path,
        spec: FinishSpec,
        preview: &RgbaImage,
        width: u32,
        height: u32,
        scale_factor: f32,
        ocr_text: Option<String>,
    ) -> Result<Self> {
        let FinishSpec {
            mut reservation,
            kind,
            hdr,
        } = spec;
        let thumbnail = &reservation.thumbnail;
        let (preview_width, preview_height) = preview.dimensions();
        let thumb_source = if preview_height > preview_width.saturating_mul(2) && preview_width > 0
        {
            let crop_h = preview_width.saturating_mul(2).min(preview_height);
            Some(image::imageops::crop_imm(preview, 0, 0, preview_width, crop_h).to_image())
        } else if preview_width > preview_height.saturating_mul(2) && preview_height > 0 {
            let crop_w = preview_height.saturating_mul(2).min(preview_width);
            Some(image::imageops::crop_imm(preview, 0, 0, crop_w, preview_height).to_image())
        } else {
            None
        };
        let thumb_input = thumb_source.as_ref().unwrap_or(preview);
        let (tw, th) = thumb_input.dimensions();
        let scale = (THUMBNAIL_SIZE as f32 / tw.max(th).max(1) as f32).min(1.0);
        let thumb = image::imageops::thumbnail(
            thumb_input,
            ((tw as f32 * scale).round() as u32).max(1),
            ((th as f32 * scale).round() as u32).max(1),
        );
        {
            use image::ImageEncoder as _;
            let thumb_path = dir.join(thumbnail);
            let file = std::fs::File::create(&thumb_path)
                .with_context(|| format!("failed to write {thumbnail}"))?;
            let writer = std::io::BufWriter::new(file);
            image::codecs::png::PngEncoder::new_with_quality(
                writer,
                image::codecs::png::CompressionType::Fast,
                image::codecs::png::FilterType::Sub,
            )
            .write_image(
                thumb.as_raw(),
                thumb.width(),
                thumb.height(),
                image::ExtendedColorType::Rgba8,
            )
            .with_context(|| format!("failed to write {thumbnail}"))?;
        }
        let bytes = file_size(&reservation.path()) + file_size(&dir.join(thumbnail));
        reservation.finished = true;
        Ok(Self(HistoryEntry {
            id: reservation.id.clone(),
            kind,
            created_at: Utc::now(),
            file: reservation.file.clone(),
            thumbnail: Some(thumbnail.clone()),
            width,
            height,
            bytes,
            scale_factor: if scale_factor > 0.0 {
                scale_factor
            } else {
                1.0
            },
            ocr_text: ocr_text.filter(|text| !text.is_empty()),
            hdr,
        }))
    }

    pub fn entry(&self) -> &HistoryEntry {
        &self.0
    }

    #[cfg(test)]
    fn with_created_at(mut self, created_at: DateTime<Utc>) -> Self {
        self.0.created_at = created_at;
        self
    }
}


/// The capture history: files in one directory plus a JSON index, oldest first.
#[derive(Debug)]
pub struct History {
    dir: PathBuf,
    entries: Vec<HistoryEntry>,
}

impl History {
    pub fn open(dir: impl Into<PathBuf>) -> Result<Self> {
        let dir = dir.into();
        std::fs::create_dir_all(&dir)
            .with_context(|| format!("failed to create {}", dir.display()))?;
        let index = dir.join(INDEX_FILE);
        let mut entries: Vec<HistoryEntry> = match std::fs::read(&index) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|err| {
                log::warn!("ignoring corrupt history index {}: {err}", index.display());
                Vec::new()
            }),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(err) => {
                return Err(err).with_context(|| format!("failed to read {}", index.display()));
            }
        };
        let before = entries.len();
        entries.retain(|entry| {
            if let Err(err) = validate_entry(entry) {
                log::warn!("ignoring unsafe history entry {}: {err:#}", entry.id);
                return false;
            }
            match resolve_path(&dir, &entry.file) {
                Ok(path) => path.exists(),
                Err(err) => {
                    log::warn!("ignoring history entry {}: {err:#}", entry.id);
                    false
                }
            }
        });
        entries.sort_by_key(|entry| entry.created_at);
        let history = Self { dir, entries };
        if history.entries.len() != before {
            history.save()?;
        }
        Ok(history)
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn total_bytes(&self) -> u64 {
        self.entries.iter().map(|entry| entry.bytes).sum()
    }

    /// Newest first.
    pub fn entries(&self) -> impl DoubleEndedIterator<Item = &HistoryEntry> {
        self.entries.iter().rev()
    }

    pub fn get(&self, id: &str) -> Option<&HistoryEntry> {
        self.entries.iter().find(|entry| entry.id == id)
    }

    pub fn latest(&self, kind: EntryKind) -> Option<&HistoryEntry> {
        self.entries().find(|entry| entry.kind == kind)
    }

    pub fn file_path(&self, entry: &HistoryEntry) -> Result<PathBuf> {
        resolve_path(&self.dir, &entry.file)
    }

    pub fn thumbnail_path(&self, entry: &HistoryEntry) -> Result<PathBuf> {
        resolve_path(&self.dir, entry.thumbnail.as_deref().unwrap_or(&entry.file))
    }

    /// Index a new entry and prune to `limits`. Returns the pruned entries.
    /// The candidate index is persisted before memory changes or file deletion.
    pub fn insert(&mut self, entry: NewEntry, limits: Limits) -> Result<Vec<HistoryEntry>> {
        validate_entry(entry.entry())?;
        let candidate = entry.entry().clone();
        let mut next = self.entries.clone();
        next.push(entry.0);
        next.sort_by_key(|entry| entry.created_at);
        let pruned = Self::prune_entries(&mut next, limits);
        if let Err(err) = self.save_entries(&next) {
            // NewEntry has finished writing, so its reservation no longer owns
            // cleanup. Until the index is published these files are orphans;
            // remove only this candidate and keep every indexed file intact.
            self.delete_files(&candidate);
            return Err(err);
        }
        self.entries = next;
        self.delete_pruned_files(&pruned);
        Ok(pruned)
    }

    /// Drop the oldest entries until both caps hold. The newest entry is always kept.
    pub fn prune(&mut self, limits: Limits) -> Result<Vec<HistoryEntry>> {
        let mut next = self.entries.clone();
        let pruned = Self::prune_entries(&mut next, limits);
        if !pruned.is_empty() {
            self.save_entries(&next)?;
            self.entries = next;
            self.delete_pruned_files(&pruned);
        }
        Ok(pruned)
    }

    fn prune_entries(entries: &mut Vec<HistoryEntry>, limits: Limits) -> Vec<HistoryEntry> {
        let mut total = entries.iter().map(|entry| entry.bytes).sum::<u64>();
        let mut remove = 0;
        while entries.len() - remove > 1
            && (entries.len() - remove > limits.max_items || total > limits.max_bytes)
        {
            total -= entries[remove].bytes;
            remove += 1;
        }
        entries.drain(..remove).collect()
    }

    pub fn set_ocr_text(&mut self, id: &str, text: String) -> Result<bool> {
        let Some(ix) = self.entries.iter().position(|entry| entry.id == id) else {
            return Ok(false);
        };
        let mut next = self.entries.clone();
        next[ix].ocr_text = Some(text).filter(|text| !text.is_empty());
        self.save_entries(&next)?;
        self.entries = next;
        Ok(true)
    }

    pub fn remove(&mut self, id: &str) -> Result<Option<HistoryEntry>> {
        let Some(ix) = self.entries.iter().position(|entry| entry.id == id) else {
            return Ok(None);
        };
        let mut next = self.entries.clone();
        let entry = next.remove(ix);
        self.save_entries(&next)?;
        self.entries = next;
        self.delete_files(&entry);
        Ok(Some(entry))
    }

    pub fn clear(&mut self) -> Result<()> {
        self.save_entries(&[])?;
        let removed = std::mem::take(&mut self.entries);
        self.delete_pruned_files(&removed);
        Ok(())
    }

    /// Delete the files backing an entry that is not (or is no longer) indexed.
    /// Unsafe names and symlinks escaping the history directory are ignored.
    pub fn delete_files(&self, entry: &HistoryEntry) {
        if let Err(err) = validate_entry(entry) {
            log::warn!(
                "refusing to delete unsafe history entry {}: {err:#}",
                entry.id
            );
            return;
        }
        for name in std::iter::once(&entry.file).chain(entry.thumbnail.as_ref()) {
            let path = match resolve_path(&self.dir, name) {
                Ok(path) => path,
                Err(err) => {
                    log::warn!("refusing to delete history file {name:?}: {err:#}");
                    continue;
                }
            };
            if let Err(err) = std::fs::remove_file(&path)
                && err.kind() != std::io::ErrorKind::NotFound
            {
                log::warn!("failed to delete {}: {err}", path.display());
            }
        }
    }

    fn delete_pruned_files(&self, entries: &[HistoryEntry]) {
        for entry in entries {
            self.delete_files(entry);
        }
    }

    fn save_entries(&self, entries: &[HistoryEntry]) -> Result<()> {
        let json = serde_json::to_vec_pretty(entries)?;
        write_atomic(&self.dir.join(INDEX_FILE), &json)
    }

    fn save(&self) -> Result<()> {
        self.save_entries(&self.entries)
    }
}


#[cfg(test)]
mod tests;
