mod arrows;
mod baking;
mod editing;
mod styles;

use super::*;
use super::mosaic::*;
use super::paint::{text_edit_box, text_runs};
use super::raster::rgba;
use gpui_kit::{Hsla, point, px, rgb};
use snapit_capture::{HdrImage, ImageSource, RgbaImage, WatermarkSpec};
use snapit_store::AnnotationTool;
use image::Rgba;
use snapit_capture::{f16_bits_to_f32, f32_to_f16_bits};

pub(super) fn solid(width: u32, height: u32, color: [u8; 4]) -> RgbaImage {
    RgbaImage::from_pixel(width, height, Rgba(color))
}

pub(super) fn hdr_sample(width: u32, height: u32, values: &[[f32; 3]]) -> HdrImage {
    let mut raw = Vec::with_capacity(values.len() * 6);
    for value in values {
        for channel in value {
            raw.extend_from_slice(&f32_to_f16_bits(*channel).to_le_bytes());
        }
    }
    HdrImage::new(width, height, raw, 203.0)
}


pub(super) fn rect(layer: &mut Layer, from: (f32, f32), to: (f32, f32)) {
    layer.pointer_down(from.0, from.1);
    layer.pointer_move(to.0, to.1);
    layer.pointer_up();
}

