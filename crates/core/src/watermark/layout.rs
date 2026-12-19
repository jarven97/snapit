//! Single-stamp and tiled watermark placement and strip clipping.

use std::sync::Arc;

use anyhow::{Result, ensure};
use image::RgbaImage;

use super::blend::{PixelRect, RasterLayer, RasterTile};
use super::{MAX_TILES, WatermarkPlacement};

#[allow(clippy::too_many_arguments)]
pub(super) fn layout_tiles(
    base: &Arc<RgbaImage>,
    canvas_width: u32,
    canvas_height: u32,
    scale: f32,
    placement: WatermarkPlacement,
    margin_x: f32,
    margin_y: f32,
    tiled: bool,
    spacing_x: f32,
    spacing_y: f32,
    range_start: u32,
    range_rows: u32,
) -> Result<RasterLayer> {
    let tile_width = base.width();
    let tile_height = base.height();
    let margin_x = margin_x.max(0.0) * scale;
    let margin_y = margin_y.max(0.0) * scale;
    let max_x = canvas_width.saturating_sub(tile_width) as f32;
    let max_y = canvas_height.saturating_sub(tile_height) as f32;
    let anchor = |extent: f32, size: f32, margin: f32| match placement {
        WatermarkPlacement::TopLeft
        | WatermarkPlacement::MiddleLeft
        | WatermarkPlacement::BottomLeft => margin,
        WatermarkPlacement::TopCenter
        | WatermarkPlacement::Center
        | WatermarkPlacement::BottomCenter => (extent - size) * 0.5,
        WatermarkPlacement::TopRight
        | WatermarkPlacement::MiddleRight
        | WatermarkPlacement::BottomRight => extent - size - margin,
    };
    let anchor_y = |extent: f32, size: f32, margin: f32| match placement {
        WatermarkPlacement::TopLeft
        | WatermarkPlacement::TopCenter
        | WatermarkPlacement::TopRight => margin,
        WatermarkPlacement::MiddleLeft
        | WatermarkPlacement::Center
        | WatermarkPlacement::MiddleRight => (extent - size) * 0.5,
        WatermarkPlacement::BottomLeft
        | WatermarkPlacement::BottomCenter
        | WatermarkPlacement::BottomRight => extent - size - margin,
    };
    let range_end = range_start.saturating_add(range_rows).min(canvas_height);
    let mut layer = RasterLayer::default();
    if tiled {
        let step_x = tile_width as f32 + spacing_x.max(0.0) * scale;
        let step_y = tile_height as f32 + spacing_y.max(0.0) * scale;
        ensure!(
            step_x >= 1.0 && step_y >= 1.0,
            "watermark tile spacing is invalid"
        );
        let columns = if margin_x >= canvas_width as f32 {
            0
        } else if tile_width as f32 >= canvas_width as f32 - margin_x {
            1
        } else {
            (((canvas_width as f32 - margin_x - tile_width as f32) / step_x).floor() as usize)
                .saturating_add(1)
        };
        let first_row = if margin_y >= canvas_height as f32
            || tile_height as f32 >= canvas_height as f32 - margin_y
        {
            0
        } else {
            (((range_start as f32 - margin_y).max(0.0) / step_y).floor() as usize).min(
                (((canvas_height as f32 - margin_y - tile_height as f32) / step_y).floor()
                    as usize)
                    .saturating_add(1),
            )
        };
        let row_end = if margin_y >= canvas_height as f32
            || tile_height as f32 >= canvas_height as f32 - margin_y
        {
            1
        } else {
            (((range_end.saturating_sub(1) as f32 - margin_y).max(0.0) / step_y).floor() as usize)
                .saturating_add(1)
                .min(
                    (((canvas_height as f32 - margin_y - tile_height as f32) / step_y).floor()
                        as usize)
                        .saturating_add(1),
                )
        };
        // Row-bounded export must enforce the same allocation budget as a full
        // raster. Check the requested span, not the whole canvas: a large image
        // is safe when each strip stays below MAX_TILES.
        ensure!(
            columns.saturating_mul(row_end.saturating_sub(first_row)) <= MAX_TILES,
            "watermark tiling would create too many tiles"
        );
        for row in first_row..row_end {
            let y = margin_y + row as f32 * step_y;
            if (y + tile_height as f32).max(0.0) <= range_start as f32 || y >= range_end as f32 {
                continue;
            }
            for column in 0..columns {
                let x = margin_x + column as f32 * step_x;
                if let Some(tile) = clip_tile(
                    base,
                    x.round() as i64,
                    y.round() as i64,
                    canvas_width,
                    canvas_height,
                    range_start,
                    range_rows,
                ) {
                    layer.tiles.push(tile);
                }
            }
        }
    } else {
        let x = anchor(canvas_width as f32, tile_width as f32, margin_x).clamp(0.0, max_x);
        let y = anchor_y(canvas_height as f32, tile_height as f32, margin_y).clamp(0.0, max_y);
        if let Some(tile) = clip_tile(
            base,
            x.round() as i64,
            y.round() as i64,
            canvas_width,
            canvas_height,
            range_start,
            range_rows,
        ) {
            layer.tiles.push(tile);
        }
    }
    Ok(layer)
}

fn clip_tile(
    base: &Arc<RgbaImage>,
    x: i64,
    y: i64,
    canvas_width: u32,
    canvas_height: u32,
    range_start: u32,
    range_rows: u32,
) -> Option<RasterTile> {
    let range_end = range_start.saturating_add(range_rows).min(canvas_height);
    let left = x.max(0).min(canvas_width as i64) as u32;
    let top = y.max(range_start as i64).min(range_end as i64) as u32;
    let right = (x + base.width() as i64).max(0).min(canvas_width as i64) as u32;
    let bottom = (y + base.height() as i64)
        .max(range_start as i64)
        .min(range_end as i64) as u32;
    if right <= left || bottom <= top {
        return None;
    }
    Some(RasterTile {
        bounds: PixelRect {
            x: left,
            y: top - range_start,
            width: right - left,
            height: bottom - top,
        },
        image: Arc::clone(base),
        src_x: (left as i64 - x) as u32,
        src_y: (top as i64 - y) as u32,
    })
}

