//! Watermark specification, multi-element stamp composition, and tiled rasterization.

mod blend;
mod layout;
mod render;
#[cfg(test)]
mod tests;

use std::sync::Arc;

use anyhow::{Result, ensure};
use image::RgbaImage;
use tiny_skia::Transform;

pub use self::blend::{
    PixelRect, RasterLayer, RasterTile, blend_hdr_srgb, f16_bits_to_f32, f32_to_f16_bits,
};
pub use self::render::{load_watermark_image, register_watermark_font};

use self::blend::composite_rgba_onto;
use self::layout::layout_tiles;
use self::render::{render_image, render_text, rotate_rgba, rotate_rgba_with_offset};

const MAX_IMAGE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_IMAGE_PIXELS: u64 = 64 * 1024 * 1024;
const MAX_IMAGE_SIDE: u32 = 8192;
const MAX_TILES: usize = 4096;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WatermarkPlacement {
    #[default]
    TopLeft,
    TopCenter,
    TopRight,
    MiddleLeft,
    Center,
    MiddleRight,
    BottomLeft,
    BottomCenter,
    BottomRight,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TextWatermark {
    pub content: String,
    pub font_size: f32,
    pub color: [u8; 3],
    pub bold: bool,
    pub shadow: bool,
    pub stroke_width: f32,
    pub stroke_color: [u8; 3],
    pub background: bool,
    pub background_color: [u8; 3],
    pub background_opacity: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ImageWatermark {
    pub image: Arc<RgbaImage>,
    pub width: f32,
    pub corner_radius: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum WatermarkElementKind {
    Text(TextWatermark),
    Image(ImageWatermark),
}

#[derive(Clone, Debug, PartialEq)]
pub struct WatermarkElement {
    pub kind: WatermarkElementKind,
    pub x: f32,
    pub y: f32,
    pub rotation_degrees: f32,
    pub scale: f32,
    pub opacity: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ElementBounds {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

#[derive(Clone, Debug)]
pub struct ComposedStamp {
    pub image: RgbaImage,
    pub logical_origin_x: f32,
    pub logical_origin_y: f32,
    pub logical_width: f32,
    pub logical_height: f32,
    pub rendered_element_bounds: Vec<ElementBounds>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct WatermarkSpec {
    pub elements: Vec<WatermarkElement>,
    pub placement: WatermarkPlacement,
    pub margin_x: f32,
    pub margin_y: f32,
    pub rotation_degrees: f32,
    pub scale: f32,
    pub tiled: bool,
    pub tile_spacing_x: f32,
    pub tile_spacing_y: f32,
}

impl Default for WatermarkSpec {
    fn default() -> Self {
        Self {
            elements: Vec::new(),
            placement: WatermarkPlacement::TopLeft,
            margin_x: 24.0,
            margin_y: 24.0,
            rotation_degrees: 0.0,
            scale: 1.0,
            tiled: false,
            tile_spacing_x: 160.0,
            tile_spacing_y: 96.0,
        }
    }
}

struct PlacedElement {
    image: RgbaImage,
    left: f32,
    top: f32,
}

impl WatermarkSpec {
    pub fn is_enabled(&self) -> bool {
        !self.elements.is_empty()
    }

    pub fn compose_stamp(&self, layout_scale: f32) -> Result<ComposedStamp> {
        ensure!(self.is_enabled(), "watermark has no elements");
        let scale = if layout_scale.is_finite() && layout_scale > 0.0 {
            layout_scale
        } else {
            1.0
        };
        let design_scale = if self.scale.is_finite() && self.scale > 0.0 {
            self.scale
        } else {
            1.0
        };
        let combined_scale = scale * design_scale;

        let mut placed = Vec::with_capacity(self.elements.len());
        let mut min_x = f32::INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut max_y = f32::NEG_INFINITY;

        for element in &self.elements {
            let element_scale = if element.scale.is_finite() && element.scale > 0.0 {
                element.scale
            } else {
                1.0
            };
            let opacity = if element.opacity.is_finite() {
                element.opacity.clamp(0.0, 1.0)
            } else {
                0.65
            };
            let unrotated = match &element.kind {
                WatermarkElementKind::Text(text) => {
                    render_text(text, combined_scale * element_scale, opacity)?
                }
                WatermarkElementKind::Image(image) => {
                    render_image(image, combined_scale * element_scale, opacity)?
                }
            };
            let (uw, uh) = unrotated.dimensions();
            let image =
                if element.rotation_degrees.is_finite() && element.rotation_degrees.abs() > 0.01 {
                    rotate_rgba(&unrotated, element.rotation_degrees)?
                } else {
                    unrotated
                };
            let (rw, rh) = image.dimensions();
            let ex = if element.x.is_finite() {
                element.x
            } else {
                0.0
            };
            let ey = if element.y.is_finite() {
                element.y
            } else {
                0.0
            };
            let left = ex * combined_scale + (uw as f32 - rw as f32) * 0.5;
            let top = ey * combined_scale + (uh as f32 - rh as f32) * 0.5;
            min_x = min_x.min(left);
            min_y = min_y.min(top);
            max_x = max_x.max(left + rw as f32);
            max_y = max_y.max(top + rh as f32);
            placed.push(PlacedElement { image, left, top });
        }

        let origin_x = min_x.floor();
        let origin_y = min_y.floor();
        let right = max_x.ceil();
        let bottom = max_y.ceil();
        let stamp_width_f = (right - origin_x).max(1.0);
        let stamp_height_f = (bottom - origin_y).max(1.0);
        ensure!(
            stamp_width_f <= MAX_IMAGE_SIDE as f32 && stamp_height_f <= MAX_IMAGE_SIDE as f32,
            "watermark elements are too far apart (exceeds {MAX_IMAGE_SIDE} pixels)"
        );
        let stamp_width = stamp_width_f as u32;
        let stamp_height = stamp_height_f as u32;
        ensure!(
            u64::from(stamp_width) * u64::from(stamp_height) <= MAX_IMAGE_PIXELS,
            "composed watermark exceeds {MAX_IMAGE_PIXELS} pixels"
        );

        let mut canvas = RgbaImage::new(stamp_width, stamp_height);
        let mut local_boxes = Vec::with_capacity(placed.len());
        for item in &placed {
            let x = (item.left - origin_x).round().max(0.0) as u32;
            let y = (item.top - origin_y).round().max(0.0) as u32;
            composite_rgba_onto(&mut canvas, &item.image, x, y);
            local_boxes.push((
                item.left - origin_x,
                item.top - origin_y,
                item.image.width() as f32,
                item.image.height() as f32,
            ));
        }

        let (final_image, rendered_element_bounds) =
            if self.rotation_degrees.is_finite() && self.rotation_degrees.abs() > 0.01 {
                let (rotated, rot_min_x, rot_min_y) =
                    rotate_rgba_with_offset(&canvas, self.rotation_degrees)?;
                let transform = Transform::from_translate(-rot_min_x, -rot_min_y)
                    .pre_concat(Transform::from_rotate(self.rotation_degrees));
                let bounds = local_boxes
                    .into_iter()
                    .map(|(bx, by, bw, bh)| {
                        let corners = [(bx, by), (bx + bw, by), (bx, by + bh), (bx + bw, by + bh)];
                        let mut b_min_x = f32::INFINITY;
                        let mut b_min_y = f32::INFINITY;
                        let mut b_max_x = f32::NEG_INFINITY;
                        let mut b_max_y = f32::NEG_INFINITY;
                        for (cx, cy) in corners {
                            let mut pt = tiny_skia::Point::from_xy(cx, cy);
                            transform.map_point(&mut pt);
                            b_min_x = b_min_x.min(pt.x);
                            b_min_y = b_min_y.min(pt.y);
                            b_max_x = b_max_x.max(pt.x);
                            b_max_y = b_max_y.max(pt.y);
                        }
                        ElementBounds {
                            x: b_min_x / scale,
                            y: b_min_y / scale,
                            width: (b_max_x - b_min_x).max(1.0) / scale,
                            height: (b_max_y - b_min_y).max(1.0) / scale,
                        }
                    })
                    .collect();
                (rotated, bounds)
            } else {
                let bounds = local_boxes
                    .into_iter()
                    .map(|(bx, by, bw, bh)| ElementBounds {
                        x: bx / scale,
                        y: by / scale,
                        width: bw / scale,
                        height: bh / scale,
                    })
                    .collect();
                (canvas, bounds)
            };

        Ok(ComposedStamp {
            image: final_image,
            logical_origin_x: origin_x / combined_scale,
            logical_origin_y: origin_y / combined_scale,
            logical_width: (right - origin_x) / combined_scale,
            logical_height: (bottom - origin_y) / combined_scale,
            rendered_element_bounds,
        })
    }

    pub fn rasterize(&self, width: u32, height: u32, layout_scale: f32) -> Result<RasterLayer> {
        if !self.is_enabled() || width == 0 || height == 0 {
            return Ok(RasterLayer::default());
        }
        let scale = if layout_scale.is_finite() && layout_scale > 0.0 {
            layout_scale
        } else {
            1.0
        };
        let design_scale = if self.scale.is_finite() && self.scale > 0.0 {
            self.scale
        } else {
            1.0
        };
        #[cfg(not(target_family = "wasm"))]
        let started = std::time::Instant::now();
        let stamp = self.compose_stamp(scale)?;
        let (stamp_w, stamp_h) = stamp.image.dimensions();
        let base = Arc::new(stamp.image);
        let layer = layout_tiles(
            &base,
            width,
            height,
            scale,
            self.placement,
            self.margin_x,
            self.margin_y,
            self.tiled,
            self.tile_spacing_x,
            self.tile_spacing_y,
            0,
            height,
        )?;
        #[cfg(not(target_family = "wasm"))]
        log::info!(
            "watermark raster: canvas={width}x{height}, scale={scale:.3}, design_scale={design_scale:.3}, elements={}, tile={stamp_w}x{stamp_h}, tiles={}, {:.2} ms",
            self.elements.len(),
            layer.tiles.len(),
            started.elapsed().as_secs_f64() * 1000.0
        );
        #[cfg(target_family = "wasm")]
        let _ = (design_scale, stamp_w, stamp_h);
        Ok(layer)
    }

    pub fn rasterize_rows(
        &self,
        width: u32,
        height: u32,
        start: u32,
        rows: u32,
        layout_scale: f32,
    ) -> Result<RasterLayer> {
        if !self.is_enabled() || width == 0 || height == 0 || rows == 0 {
            return Ok(RasterLayer::default());
        }
        let start = start.min(height);
        let rows = rows.min(height - start);
        let scale = if layout_scale.is_finite() && layout_scale > 0.0 {
            layout_scale
        } else {
            1.0
        };
        let stamp = self.compose_stamp(scale)?;
        let base = Arc::new(stamp.image);
        layout_tiles(
            &base,
            width,
            height,
            scale,
            self.placement,
            self.margin_x,
            self.margin_y,
            self.tiled,
            self.tile_spacing_x,
            self.tile_spacing_y,
            start,
            rows,
        )
    }
}

