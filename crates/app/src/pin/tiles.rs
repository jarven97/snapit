//! Tile slicing, viewport visibility, and retry state for pinned long images.

use std::{
    collections::HashMap,
    ops::Range,
    sync::Arc,
};

use anyhow::{Context as _, Result, ensure};
use gpui_kit::RenderImage;
use snapit_capture::ImageSource;

use crate::session;

pub(super) const TILE_OVERSCAN: usize = 1;
pub(super) const TILE_BYTES: usize = 16 * 1024 * 1024;
pub(super) const MAX_TILE_ROWS: u32 = 2048;
pub(super) const MAX_TILE_ATTEMPTS: u8 = 3;

#[derive(Clone, Copy)]
pub(super) struct PinTile {
    pub(super) id: usize,
    pub(super) y: u32,
    pub(super) height: u32,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct TileFailure {
    pub(super) revision: u64,
    pub(super) error: String,
    pub(super) attempts: u8,
}

#[derive(Default)]
pub(super) struct TileLoadState {
    pub(super) failures: HashMap<usize, TileFailure>,
}

impl TileLoadState {
    pub(super) fn can_attempt(&self, tile_id: usize, revision: u64) -> bool {
        self.failures.get(&tile_id).is_none_or(|failure| {
            failure.revision != revision || failure.attempts < MAX_TILE_ATTEMPTS
        })
    }

    pub(super) fn fail(&mut self, tile_id: usize, revision: u64, error: String) {
        let failure = self.failures.entry(tile_id).or_insert_with(|| TileFailure {
            revision,
            error: String::new(),
            attempts: 0,
        });
        if failure.revision == revision {
            failure.attempts = failure.attempts.saturating_add(1);
        } else {
            failure.revision = revision;
            failure.attempts = 1;
        }
        failure.error = error;
    }

    pub(super) fn loaded(&mut self, tile_id: usize) {
        self.failures.remove(&tile_id);
    }

    pub(super) fn retry(&mut self, tile_id: usize) -> bool {
        self.failures.remove(&tile_id).is_some()
    }

    pub(super) fn retain(&mut self, visible: &Range<usize>) {
        self.failures.retain(|tile_id, _| visible.contains(tile_id));
    }

    pub(super) fn error(&self, tile_id: usize, revision: u64) -> Option<&str> {
        self.failures
            .get(&tile_id)
            .filter(|failure| failure.revision == revision && failure.attempts >= MAX_TILE_ATTEMPTS)
            .map(|failure| failure.error.as_str())
    }
}

pub(super) fn tile_rows(width: u32) -> Result<u32> {
    ensure!(width > 0, "pin tile width is zero");
    let row_bytes = (width as usize)
        .checked_mul(4)
        .context("pin tile row is too large")?;
    ensure!(
        row_bytes <= TILE_BYTES,
        "pin tile row is {:.2} MiB, exceeding the {:.0} MiB tile budget",
        row_bytes as f64 / (1024.0 * 1024.0),
        TILE_BYTES as f64 / (1024.0 * 1024.0)
    );
    Ok((TILE_BYTES / row_bytes.max(1)).clamp(1, MAX_TILE_ROWS as usize) as u32)
}

pub(super) fn describe_pin_tiles(width: u32, height: u32) -> Result<Vec<PinTile>> {
    if width == 0 || height == 0 {
        return Ok(Vec::new());
    }
    let rows = tile_rows(width)?;
    let count = height.div_ceil(rows) as usize;
    Ok((0..count)
        .map(|id| {
            let y = id as u32 * rows;
            PinTile {
                id,
                y,
                height: rows.min(height - y),
            }
        })
        .collect())
}

pub(super) fn build_pin_tile(image: &ImageSource, tile: PinTile) -> Result<Arc<RenderImage>> {
    let rows = image.read_rows(tile.y, tile.height)?;
    Ok(session::render_image(&rows))
}

pub(super) fn visible_tile_range(
    image_width: u32,
    image_height: u32,
    scale: f32,
    zoom: f32,
    visible: Range<f32>,
    overscan: usize,
) -> Range<usize> {
    if image_width == 0
        || image_height == 0
        || !scale.is_finite()
        || scale <= 0.0
        || !zoom.is_finite()
        || zoom <= 0.0
    {
        return 0..0;
    }
    let display_height = image_height as f32 / scale * zoom;
    let start = visible.start.clamp(0.0, display_height) * scale / zoom;
    let end = visible.end.clamp(0.0, display_height) * scale / zoom;
    if !start.is_finite() || !end.is_finite() || end <= start {
        return 0..0;
    }

    let rows = match tile_rows(image_width) {
        Ok(rows) => rows as usize,
        Err(_) => return 0..0,
    };
    let count = image_height.div_ceil(rows as u32) as usize;
    let first = (start.floor() as usize / rows).min(count);
    let end = (end.ceil() as usize).div_ceil(rows).min(count);
    first.saturating_sub(overscan)..end.saturating_add(overscan).min(count)
}

pub(super) fn retain_visible_tiles(cache: &mut HashMap<usize, Arc<RenderImage>>, visible: &Range<usize>) {
    cache.retain(|tile_id, _| visible.contains(tile_id));
}

