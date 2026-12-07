//! Tiling layout, 2D crop rectangle math, and viewport zoom/pan geometry.

use std::{collections::HashMap, ops::Range, sync::Arc};

use anyhow::Context as _;
use gpui_kit::{Bounds, CursorStyle, MouseButton, Pixels, Point, RenderImage, Size, point, px, size};
use snapit_capture::{HdrImage, ImageSource};

use crate::annotate::{self, Shape};
use crate::session;

use super::{
    MAX_TILE_ATTEMPTS, MAX_TILE_ROWS, MAX_ZOOM, MIN_CROP_SIZE_PX, MIN_ZOOM, TILE_BYTES,
    VIEWPORT_PADDING_PX,
};

#[derive(Clone, Copy)]
pub(super) struct EditorTile {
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct CropRect {
    pub(super) left: u32,
    pub(super) top: u32,
    pub(super) right: u32,
    pub(super) bottom: u32,
}

impl CropRect {
    pub(super) fn full(width: u32, height: u32) -> Self {
        Self {
            left: 0,
            top: 0,
            right: width,
            bottom: height,
        }
    }

    pub(super) fn width(self) -> u32 {
        self.right.saturating_sub(self.left)
    }

    pub(super) fn height(self) -> u32 {
        self.bottom.saturating_sub(self.top)
    }

    pub(super) fn is_cropped(self, img_w: u32, img_h: u32) -> bool {
        self.left > 0 || self.top > 0 || self.right < img_w || self.bottom < img_h
    }

    pub(super) fn contains(self, px_x: u32, px_y: u32) -> bool {
        px_x >= self.left && px_x <= self.right && px_y >= self.top && px_y <= self.bottom
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CropHandle {
    Top,
    Bottom,
    Left,
    Right,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
    Move,
    New,
}

impl CropHandle {
    pub(super) fn cursor(self) -> CursorStyle {
        match self {
            Self::Top | Self::Bottom => CursorStyle::ResizeUpDown,
            Self::Left | Self::Right => CursorStyle::ResizeLeftRight,
            Self::TopLeft | Self::BottomRight => CursorStyle::ResizeUpLeftDownRight,
            Self::TopRight | Self::BottomLeft => CursorStyle::ResizeUpRightDownLeft,
            Self::Move => CursorStyle::ClosedHand,
            Self::New => CursorStyle::Crosshair,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct CropDrag {
    pub(super) handle: CropHandle,
    pub(super) start_px: [i32; 2],
    pub(super) start_crop: CropRect,
    pub(super) moved: bool,
}

pub(super) fn apply_crop_drag(
    start: CropRect,
    handle: CropHandle,
    start_px: [i32; 2],
    curr_px: [i32; 2],
    img_w: u32,
    img_h: u32,
) -> CropRect {
    let min_w = MIN_CROP_SIZE_PX.min(img_w) as i32;
    let min_h = MIN_CROP_SIZE_PX.min(img_h) as i32;
    let w_max = img_w as i32;
    let h_max = img_h as i32;
    let cx = curr_px[0].clamp(0, w_max);
    let cy = curr_px[1].clamp(0, h_max);
    let dx = curr_px[0] - start_px[0];
    let dy = curr_px[1] - start_px[1];

    let (mut l, mut t, mut r, mut b) = (
        start.left as i32,
        start.top as i32,
        start.right as i32,
        start.bottom as i32,
    );
    match handle {
        CropHandle::Top => t = cy.min(b - min_h).max(0),
        CropHandle::Bottom => b = cy.max(t + min_h).min(h_max),
        CropHandle::Left => l = cx.min(r - min_w).max(0),
        CropHandle::Right => r = cx.max(l + min_w).min(w_max),
        CropHandle::TopLeft => {
            l = cx.min(r - min_w).max(0);
            t = cy.min(b - min_h).max(0);
        }
        CropHandle::TopRight => {
            r = cx.max(l + min_w).min(w_max);
            t = cy.min(b - min_h).max(0);
        }
        CropHandle::BottomLeft => {
            l = cx.min(r - min_w).max(0);
            b = cy.max(t + min_h).min(h_max);
        }
        CropHandle::BottomRight => {
            r = cx.max(l + min_w).min(w_max);
            b = cy.max(t + min_h).min(h_max);
        }
        CropHandle::Move => {
            let cw = r - l;
            let ch = b - t;
            l = (l + dx).clamp(0, (w_max - cw).max(0));
            t = (t + dy).clamp(0, (h_max - ch).max(0));
            r = l + cw;
            b = t + ch;
        }
        CropHandle::New => {
            let sx = start_px[0].clamp(0, w_max);
            let sy = start_px[1].clamp(0, h_max);
            let (mut nl, mut nr) = if cx >= sx { (sx, cx) } else { (cx, sx) };
            let (mut nt, mut nb) = if cy >= sy { (sy, cy) } else { (cy, sy) };
            if nr - nl < min_w {
                if cx >= sx {
                    nr = (nl + min_w).min(w_max);
                    nl = (nr - min_w).max(0);
                } else {
                    nl = (nr - min_w).max(0);
                    nr = (nl + min_w).min(w_max);
                }
            }
            if nb - nt < min_h {
                if cy >= sy {
                    nb = (nt + min_h).min(h_max);
                    nt = (nb - min_h).max(0);
                } else {
                    nt = (nb - min_h).max(0);
                    nb = (nt + min_h).min(h_max);
                }
            }
            l = nl;
            t = nt;
            r = nr;
            b = nb;
        }
    }
    CropRect {
        left: l.clamp(0, w_max) as u32,
        top: t.clamp(0, h_max) as u32,
        right: r.clamp(0, w_max) as u32,
        bottom: b.clamp(0, h_max) as u32,
    }
}

pub(super) fn tile_rows(width: u32) -> anyhow::Result<u32> {
    anyhow::ensure!(width > 0, "editor tile width is zero");
    let row_bytes = (width as usize)
        .checked_mul(4)
        .context("editor tile row is too large")?;
    anyhow::ensure!(
        row_bytes <= TILE_BYTES,
        "editor tile row is {:.2} MiB, exceeding the {:.0} MiB tile budget",
        row_bytes as f64 / (1024.0 * 1024.0),
        TILE_BYTES as f64 / (1024.0 * 1024.0)
    );
    Ok((TILE_BYTES / row_bytes).clamp(1, MAX_TILE_ROWS as usize) as u32)
}

pub(super) fn describe_tiles(width: u32, height: u32) -> anyhow::Result<Vec<EditorTile>> {
    if width == 0 || height == 0 {
        return Ok(Vec::new());
    }
    let tile_rows = tile_rows(width)?;
    let count = height.div_ceil(tile_rows) as usize;
    Ok((0..count)
        .map(|ix| {
            let y = ix as u32 * tile_rows;
            EditorTile {
                id: ix,
                y,
                height: tile_rows.min(height - y),
            }
        })
        .collect())
}

pub(super) fn build_tile(image: &ImageSource, tile: EditorTile) -> anyhow::Result<Arc<RenderImage>> {
    let slice = image.read_rows(tile.y, tile.height)?;
    Ok(session::render_image(&slice))
}

pub(super) fn visible_tile_range(
    // `visible` is a half-open range in canvas display coordinates.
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
    first.saturating_sub(overscan)..(end.saturating_add(overscan)).min(count)
}

pub(super) fn retain_visible_tiles<T>(cache: &mut HashMap<usize, T>, visible: &Range<usize>) {
    cache.retain(|tile_id, _| visible.contains(tile_id));
}

pub(super) struct CroppedEditorContent {
    pub(super) image: ImageSource,
    pub(super) hdr: Option<HdrImage>,
    pub(super) shapes: Option<Arc<Vec<Shape>>>,
}

/// Crop `image` (and optional HDR original) to `crop` and shift annotation
/// shapes into the cropped coordinate space.
pub(super) fn crop_and_shift_shapes(
    image: &ImageSource,
    hdr: Option<&HdrImage>,
    shapes: &[Shape],
    scale: f32,
    crop: CropRect,
) -> anyhow::Result<CroppedEditorContent> {
    let (width, height) = image.dimensions();
    let left = crop.left.min(width.saturating_sub(1));
    let top = crop.top.min(height.saturating_sub(1));
    let right = crop.right.clamp(left + 1, width);
    let bottom = crop.bottom.clamp(top + 1, height);
    let full = left == 0 && top == 0 && right == width && bottom == height;
    let cropped = match image {
        ImageSource::Memory(_) if full => image.clone(),
        ImageSource::Memory(image) => ImageSource::Memory(Arc::new(
            image::imageops::crop_imm(image.as_ref(), left, top, right - left, bottom - top)
                .to_image(),
        )),
        ImageSource::Disk(_) if full => image.clone(),
        ImageSource::Disk(image) => {
            ImageSource::Disk(Arc::new(image.crop(left, top, right, bottom)?))
        }
    };
    let cropped_hdr = if shapes.is_empty() {
        hdr.and_then(|hdr| {
            if full {
                Some(hdr.clone())
            } else {
                hdr.crop(left, top, right - left, bottom - top)
            }
        })
    } else {
        None
    };
    let shifted = if shapes.is_empty() {
        None
    } else {
        let safe_scale = scale.max(0.1);
        let dx = -(left as f32 / safe_scale);
        let dy = -(top as f32 / safe_scale);
        Some(Arc::new(annotate::shift_shapes(shapes, dx, dy)))
    };
    Ok(CroppedEditorContent {
        image: cropped,
        hdr: cropped_hdr,
        shapes: shifted,
    })
}

#[derive(Clone, Copy, Debug)]
pub(super) struct PanDrag {
    pub(super) button: MouseButton,
    pub(super) start_pos: Point<Pixels>,
    pub(super) start_offset: Point<Pixels>,
}

pub(super) fn pinch_zoom(base: f32, delta: f32) -> f32 {
    (base * (1.0 + delta).max(0.01)).clamp(MIN_ZOOM, MAX_ZOOM)
}

pub(super) fn wheel_zoom(base: f32, delta_y: f32) -> f32 {
    (base * (delta_y * 0.004).exp()).clamp(MIN_ZOOM, MAX_ZOOM)
}

pub(super) fn editor_content_size(logical_w: f32, logical_h: f32, zoom: f32) -> Size<Pixels> {
    let disp_w = (logical_w * zoom).max(1.0);
    let disp_h = (logical_h * zoom).max(1.0);
    size(
        px(disp_w + VIEWPORT_PADDING_PX * 2.0),
        px(disp_h + VIEWPORT_PADDING_PX * 2.0),
    )
}

pub(super) fn clamp_scroll_offset(
    offset: Point<Pixels>,
    viewport_size: Size<Pixels>,
    content_size: Size<Pixels>,
) -> Point<Pixels> {
    let min_x = -(content_size.width.as_f32() - viewport_size.width.as_f32()).max(0.0);
    let min_y = -(content_size.height.as_f32() - viewport_size.height.as_f32()).max(0.0);
    point(
        px(offset.x.as_f32().clamp(min_x, 0.0)),
        px(offset.y.as_f32().clamp(min_y, 0.0)),
    )
}

pub(super) fn zoomed_scroll_offset(
    current_offset: Point<Pixels>,
    viewport: Bounds<Pixels>,
    anchor: Point<Pixels>,
    logical_size: (f32, f32),
    old_zoom: f32,
    new_zoom: f32,
) -> Point<Pixels> {
    let inner_w = (viewport.size.width.as_f32() - VIEWPORT_PADDING_PX * 2.0).max(0.0);
    let old_disp_w = (logical_size.0 * old_zoom).max(1.0);
    let new_disp_w = (logical_size.0 * new_zoom).max(1.0);
    let old_pad_x = ((inner_w - old_disp_w) * 0.5).max(0.0);
    let new_pad_x = ((inner_w - new_disp_w) * 0.5).max(0.0);

    let anchor_vx = (anchor.x - viewport.origin.x).as_f32();
    let anchor_vy = (anchor.y - viewport.origin.y).as_f32();
    let local_x = anchor_vx - current_offset.x.as_f32() - VIEWPORT_PADDING_PX - old_pad_x;
    let local_y = anchor_vy - current_offset.y.as_f32() - VIEWPORT_PADDING_PX;

    let ratio = new_zoom / old_zoom.max(0.001);
    let raw_x = anchor_vx - VIEWPORT_PADDING_PX - new_pad_x - local_x * ratio;
    let raw_y = anchor_vy - VIEWPORT_PADDING_PX - local_y * ratio;
    clamp_scroll_offset(
        point(px(raw_x), px(raw_y)),
        viewport.size,
        editor_content_size(logical_size.0, logical_size.1, new_zoom),
    )
}

