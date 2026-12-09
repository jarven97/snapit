//! Mosaic block sampling, bounded LRU cache, live GPUI quad painting, and
//! SDR/HDR raster pixelation.

use std::sync::Arc;

use gpui_kit::{Bounds, Pixels, Point, RenderImage, Window, fill, point, px, size};
use snapit_capture::{ImageSource, RgbaImage, f16_bits_to_f32, f32_to_f16_bits};

use super::{MIN_SPAN, aabb};

pub(super) fn pixelate_hdr(
    raw: &mut [u8],
    width: u32,
    height: u32,
    region: (i32, i32, u32, u32),
    block: u32,
) {
    let (x, y, w, h) = region;
    let width = width as i32;
    let height = height as i32;
    let x0 = x.max(0);
    let y0 = y.max(0);
    let x1 = x.saturating_add_unsigned(w).min(width);
    let y1 = y.saturating_add_unsigned(h).min(height);
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let block = block.max(2) as i32;
    let mut row = y0;
    while row < y1 {
        let bh = block.min(y1 - row);
        let mut col = x0;
        while col < x1 {
            let bw = block.min(x1 - col);
            let average = average_hdr(raw, width as u32, col, row, col + bw, row + bh);
            for py in row..row + bh {
                for px in col..col + bw {
                    let start = ((py as u32 * width as u32 + px as u32) * 6) as usize;
                    for (channel, value) in average.iter().enumerate() {
                        let bits = f32_to_f16_bits(*value);
                        let at = start + channel * 2;
                        raw[at..at + 2].copy_from_slice(&bits.to_le_bytes());
                    }
                }
            }
            col += bw;
        }
        row += bh;
    }
}

fn average_hdr(raw: &[u8], width: u32, x0: i32, y0: i32, x1: i32, y1: i32) -> [f32; 3] {
    let mut sum = [0.0_f32; 3];
    let mut count = 0.0_f32;
    for y in y0..y1 {
        for x in x0..x1 {
            let start = ((y as u32 * width + x as u32) * 6) as usize;
            let samples = [
                f16_bits_to_f32(u16::from_le_bytes([raw[start], raw[start + 1]])),
                f16_bits_to_f32(u16::from_le_bytes([raw[start + 2], raw[start + 3]])),
                f16_bits_to_f32(u16::from_le_bytes([raw[start + 4], raw[start + 5]])),
            ];
            for (total, sample) in sum.iter_mut().zip(samples) {
                *total += sample;
            }
            count += 1.0;
        }
    }
    if count == 0.0 {
        [0.0; 3]
    } else {
        [sum[0] / count, sum[1] / count, sum[2] / count]
    }
}

/// The region pixels a mosaic samples, plus a stamp that changes whenever
/// those pixels do. The block cache keys on the stamp so a new region can
/// never inherit the previous frame's colours.
#[derive(Clone, Copy)]
pub(crate) struct MosaicSource<'a> {
    pub image: MosaicImage<'a>,
    pub stamp: u64,
    /// Shape/clip coordinates are logical; this converts them to source pixels.
    /// Full-resolution captures use their layout scale, while a downscaled
    /// preview uses `tile.width * layout_scale / snapshot.width`.
    pub pixels_per_logical_unit: f32,
    pub origin: [f32; 2],
    /// Legacy full-resolution constructors inherit the paint scale. Explicit
    /// preview constructors provide their own ratio and set this to false.
    use_layout_scale: bool,
}

#[derive(Clone, Copy)]
pub(crate) enum MosaicImage<'a> {
    Memory(&'a RgbaImage),
    Source(&'a ImageSource),
}

impl<'a> MosaicSource<'a> {
    pub fn memory(image: &'a RgbaImage, stamp: u64) -> Self {
        Self {
            image: MosaicImage::Memory(image),
            stamp,
            pixels_per_logical_unit: 1.0,
            origin: [0.0, 0.0],
            use_layout_scale: true,
        }
    }

    pub fn source(image: &'a ImageSource, stamp: u64) -> Self {
        Self {
            image: MosaicImage::Source(image),
            stamp,
            pixels_per_logical_unit: 1.0,
            origin: [0.0, 0.0],
            use_layout_scale: true,
        }
    }

    #[cfg(test)]
    pub fn source_at(image: &'a RgbaImage, stamp: u64, origin: [f32; 2]) -> Self {
        Self {
            image: MosaicImage::Memory(image),
            stamp,
            pixels_per_logical_unit: 1.0,
            origin,
            use_layout_scale: true,
        }
    }

    /// A source whose logical-to-pixel ratio differs from the paint layout
    /// scale. For a preview tile pass
    /// `tile.width * layout_scale / snapshot.width`; geometry stays logical.
    pub fn source_at_with_ratio(
        image: &'a RgbaImage,
        stamp: u64,
        origin: [f32; 2],
        pixels_per_logical_unit: f32,
    ) -> Self {
        Self {
            image: MosaicImage::Memory(image),
            stamp,
            pixels_per_logical_unit: if pixels_per_logical_unit.is_finite()
                && pixels_per_logical_unit > 0.0
            {
                pixels_per_logical_unit
            } else {
                1.0
            },
            origin,
            use_layout_scale: false,
        }
    }

    pub(super) fn for_paint(mut self, layout_scale: f32) -> Self {
        if self.use_layout_scale {
            self.pixels_per_logical_unit = if layout_scale.is_finite() && layout_scale > 0.0 {
                layout_scale
            } else {
                1.0
            };
            self.use_layout_scale = false;
        }
        self
    }
}

/// One block of a mosaic and the colour sampled for it.
#[derive(Clone, Copy)]
pub(super) struct MosaicBlock {
    /// Local to the selection, like the shape it belongs to.
    pub(super) at: [f32; 2],
    pub(super) size: [f32; 2],
    pub(super) color: [u8; 4],
}

/// What a set of block colours was derived from. The clip determines which
/// blocks are retained, while the *original* mosaic AABB determines their grid
/// phase. Two shapes can have the same clipped rectangle but different phases.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct MosaicKey {
    pub(super) index: usize,
    geometry: [i64; 4],
    clip: [i64; 4],
    block: i64,
    scale: i64,
    pixels_per_logical_unit: i64,
    source_origin: [i64; 2],
    stamp: u64,
    style_tag: u8,
    points_hash: u64,
}

impl MosaicKey {
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) fn new(
        index: usize,
        from: [f32; 2],
        to: [f32; 2],
        block: f32,
        scale: f32,
        clip: [f32; 4],
        source: MosaicSource<'_>,
    ) -> Self {
        Self::new_styled(index, from, to, &[], 0, block, scale, clip, source)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn new_styled(
        index: usize,
        from: [f32; 2],
        to: [f32; 2],
        points: &[[f32; 2]],
        style_tag: u8,
        block: f32,
        scale: f32,
        clip: [f32; 4],
        source: MosaicSource<'_>,
    ) -> Self {
        let (x, y, w, h) = aabb(from, to);
        let quantise = |value: f32| (f64::from(value) * 1000.0).round() as i64;
        let mut hash = points.len() as u64;
        for pt in points {
            hash = hash
                .wrapping_mul(0x9E37_79B9_7F4A_7C15)
                .wrapping_add(quantise(pt[0]) as u64)
                .wrapping_mul(0x9E37_79B9_7F4A_7C15)
                .wrapping_add(quantise(pt[1]) as u64);
        }
        Self {
            index,
            geometry: [quantise(x), quantise(y), quantise(w), quantise(h)],
            clip: [
                quantise(clip[0]),
                quantise(clip[1]),
                quantise(clip[2]),
                quantise(clip[3]),
            ],
            block: quantise(block),
            scale: quantise(scale),
            pixels_per_logical_unit: quantise(source.pixels_per_logical_unit),
            source_origin: [quantise(source.origin[0]), quantise(source.origin[1])],
            stamp: source.stamp,
            style_tag,
            points_hash: hash,
        }
    }
}

/// Block colours kept between painted frames. Averaging every block of a large
/// mosaic reads the whole region once per frame, and the canvas repaints on
/// every pointer move while the mosaic is dragged; the colours only change
/// when its rectangle, its block size or the source pixels do.
pub(crate) struct MosaicCache {
    pub(super) entries: Vec<(MosaicKey, Arc<[MosaicBlock]>)>,
    max_bytes: usize,
    max_blocks: usize,
    spotlight_mask: Option<(u64, Arc<RenderImage>)>,
    loupes: Vec<(u64, Arc<RenderImage>)>,
}

impl Default for MosaicCache {
    fn default() -> Self {
        Self::with_limits(Self::MAX_BYTES, Self::MAX_BLOCKS)
    }
}

impl MosaicCache {
    /// Enough for the mosaic being dragged plus its neighbours.
    pub(super) const KEEP: usize = 4;
    /// A four-entry limit alone is not a memory bound: a single entry can hold
    /// hundreds of thousands of blocks. Keep both a byte and a block budget.
    const MAX_BYTES: usize = 4 * 1024 * 1024;
    const MAX_BLOCKS: usize = 16_384;
    const KEEP_LOUPES: usize = 4;

    pub(super) fn with_limits(max_bytes: usize, max_blocks: usize) -> Self {
        Self {
            entries: Vec::new(),
            max_bytes,
            max_blocks,
            spotlight_mask: None,
            loupes: Vec::new(),
        }
    }

    pub(super) fn retained_bytes(&self) -> usize {
        self.entries
            .iter()
            .map(|(_, blocks)| blocks.len() * std::mem::size_of::<MosaicBlock>())
            .sum()
    }

    fn retained_blocks(&self) -> usize {
        self.entries.iter().map(|(_, blocks)| blocks.len()).sum()
    }

    pub(super) fn blocks(
        &mut self,
        key: MosaicKey,
        compute: impl FnOnce() -> Vec<MosaicBlock>,
    ) -> Arc<[MosaicBlock]> {
        if let Some(ix) = self.entries.iter().position(|(hit, _)| *hit == key) {
            // Refresh the hit so the least recently painted one is evicted.
            let entry = self.entries.remove(ix);
            let blocks = Arc::clone(&entry.1);
            self.entries.push(entry);
            return blocks;
        }

        let blocks: Arc<[MosaicBlock]> = Arc::from(compute());
        let bytes = blocks.len() * std::mem::size_of::<MosaicBlock>();
        if bytes > self.max_bytes || blocks.len() > self.max_blocks {
            // Paint this frame, but never retain an entry that alone exceeds
            // the cache budget. Arc lets an uncached result use the same API.
            log::debug!(
                "mosaic_cache: bypassing retention for oversized entry (blocks={}, bytes={})",
                blocks.len(),
                bytes
            );
            return blocks;
        }
        while !self.entries.is_empty()
            && (self.entries.len() >= Self::KEEP
                || self.retained_bytes() + bytes > self.max_bytes
                || self.retained_blocks() + blocks.len() > self.max_blocks)
        {
            let evicted = self.entries.remove(0);
            log::debug!(
                "mosaic_cache: evicted entry (index={}, blocks={})",
                evicted.0.index,
                evicted.1.len()
            );
        }
        self.entries.push((key, Arc::clone(&blocks)));
        blocks
    }

    pub(super) fn spotlight_mask(
        &mut self,
        key: u64,
        window: &mut Window,
        build: impl FnOnce() -> Arc<RenderImage>,
    ) -> Arc<RenderImage> {
        if let Some((hit, img)) = &self.spotlight_mask
            && *hit == key
        {
            return Arc::clone(img);
        }
        if let Some((_, old)) = self.spotlight_mask.take() {
            let _ = window.drop_image(old);
        }
        let img = build();
        self.spotlight_mask = Some((key, Arc::clone(&img)));
        img
    }

    pub(super) fn loupe_image(
        &mut self,
        key: u64,
        window: &mut Window,
        build: impl FnOnce() -> Arc<RenderImage>,
    ) -> Arc<RenderImage> {
        if let Some(ix) = self.loupes.iter().position(|(hit, _)| *hit == key) {
            let entry = self.loupes.remove(ix);
            let img = Arc::clone(&entry.1);
            self.loupes.push(entry);
            return img;
        }
        let img = build();
        while self.loupes.len() >= Self::KEEP_LOUPES {
            let (_, evicted) = self.loupes.remove(0);
            let _ = window.drop_image(evicted);
        }
        self.loupes.push((key, Arc::clone(&img)));
        img
    }

    /// Nothing on screen needs the source pixels any more, so the sampled
    /// colours can go too: a large mosaic holds a few megabytes of them.
    pub(crate) fn clear(&mut self) {
        self.entries.clear();
        self.spotlight_mask = None;
        self.loupes.clear();
    }
}

pub(super) fn quantize_mosaic_clip(clip: [f32; 4]) -> [f32; 4] {
    const BAND: f32 = 256.0;
    let top = if clip[1].is_finite() {
        (clip[1] / BAND).floor() * BAND
    } else {
        clip[1]
    };
    let bottom = if clip[3].is_finite() {
        (clip[3] / BAND).ceil() * BAND
    } else {
        clip[3]
    };
    [clip[0], top, clip[2], bottom]
}

/// Sample every block of a mosaic, in painting order. Split from the painting
/// so the result can be cached: the sums touch the whole region, the quads do
/// not, and only the first has to run again when nothing moved.
///
/// Blocks that sample to the same colour and touch are emitted as one wider
/// block: flat areas of a screenshot are the common case, and a mosaic at block
/// size 4 over a large region is tens of thousands of quads to paint on every
/// pointer move otherwise. The painted pixels are identical either way.
pub(super) fn mosaic_blocks(
    from: [f32; 2],
    to: [f32; 2],
    block_size: f32,
    source: MosaicSource<'_>,
    clip: [f32; 4],
) -> Vec<MosaicBlock> {
    const DISK_CHUNK_BYTES: usize = 4 * 1024 * 1024;
    let pixels_per_logical_unit = source.pixels_per_logical_unit;
    let source_height = match source.image {
        MosaicImage::Memory(image) => image.height(),
        MosaicImage::Source(image) => image.height(),
    };
    let clip = [
        clip[0] - source.origin[0],
        clip[1] - source.origin[1],
        clip[2] - source.origin[0],
        clip[3] - source.origin[1],
    ];
    let from = [from[0] - source.origin[0], from[1] - source.origin[1]];
    let to = [to[0] - source.origin[0], to[1] - source.origin[1]];
    let (x, y, w, h) = aabb(from, to);
    if w < MIN_SPAN || h < MIN_SPAN {
        return Vec::new();
    }
    let block = block_size.max(2.0);
    let mut blocks: Vec<MosaicBlock> = Vec::new();
    let vis_py_end = ((y + h).min(clip[3]) * pixels_per_logical_unit).round() as i32;
    let vis_py_end = vis_py_end.clamp(0, source_height as i32);
    let mut disk_chunk: Option<(i32, i32, RgbaImage)> = None;
    let mut row = y;
    while row < y + h {
        let bh = block.min(y + h - row);
        if row + bh <= clip[1] || row >= clip[3] {
            row += bh;
            continue;
        }
        let py_start =
            ((row * pixels_per_logical_unit).round() as i32).clamp(0, source_height as i32);
        let py_end =
            (((row + bh) * pixels_per_logical_unit).round() as i32).clamp(0, source_height as i32);
        if py_end <= py_start {
            row += bh;
            continue;
        }
        let (image, chunk_base_y) = match source.image {
            MosaicImage::Memory(image) => (image, 0),
            MosaicImage::Source(image) => {
                let need_load = !disk_chunk
                    .as_ref()
                    .is_some_and(|(s, e, _)| py_start >= *s && py_end <= *e);
                if need_load {
                    let row_bytes = (image.width() as usize * 4).max(1);
                    let max_rows = (DISK_CHUNK_BYTES / row_bytes).max(1) as i32;
                    let chunk_end = (py_start + max_rows).min(vis_py_end).max(py_end);
                    match image.read_rows(py_start as u32, (chunk_end - py_start) as u32) {
                        Ok(loaded) => {
                            disk_chunk = Some((py_start, chunk_end, loaded));
                        }
                        Err(error) => {
                            log::warn!("mosaic preview read failed: {error:#}");
                            row += bh;
                            continue;
                        }
                    }
                }
                let (chunk_start, _, loaded) = disk_chunk.as_ref().expect("disk chunk loaded");
                (loaded, *chunk_start)
            }
        };
        let mut col = x;
        while col < x + w {
            let bw = block.min(x + w - col);
            if col + bw <= clip[0] || col >= clip[2] {
                col += bw;
                continue;
            }
            let px0 = (col * pixels_per_logical_unit).round() as i32;
            let py0 = (row * pixels_per_logical_unit).round() as i32;
            let px1 = ((col + bw) * pixels_per_logical_unit).round() as i32;
            let py1 = ((row + bh) * pixels_per_logical_unit).round() as i32;
            let color = average_rgba(image, px0, py0 - chunk_base_y, px1, py1 - chunk_base_y);
            let joined = match blocks.last_mut() {
                Some(last)
                    if last.color == color
                        && last.at[1] == row
                        && last.size[1] == bh
                        && (last.at[0] + last.size[0] - col).abs() < 0.01 =>
                {
                    last.size[0] += bw;
                    true
                }
                _ => false,
            };
            if !joined {
                blocks.push(MosaicBlock {
                    at: [col, row],
                    size: [bw, bh],
                    color,
                });
            }
            col += bw;
        }
        row += bh;
    }
    for block in &mut blocks {
        block.at[0] += source.origin[0];
        block.at[1] += source.origin[1];
    }
    blocks
}

pub(super) fn paint_gpui_mosaic_zoomed(
    window: &mut Window,
    origin: Point<Pixels>,
    blocks: &[MosaicBlock],
    zoom: f32,
) {
    for block in blocks {
        let bounds = Bounds::new(
            point(
                origin.x + px(block.at[0] * zoom),
                origin.y + px(block.at[1] * zoom),
            ),
            size(px(block.size[0] * zoom), px(block.size[1] * zoom)),
        );
        window.paint_quad(fill(
            bounds,
            gpui_kit::Rgba {
                r: block.color[0] as f32 / 255.0,
                g: block.color[1] as f32 / 255.0,
                b: block.color[2] as f32 / 255.0,
                a: 1.0,
            },
        ));
    }
}

pub(super) fn pixelate(
    data: &mut [u8],
    width: u32,
    height: u32,
    region: (i32, i32, u32, u32),
    block: u32,
) {
    let (x, y, w, h) = region;
    let x0 = x.max(0);
    let y0 = y.max(0);
    let x1 = (x.saturating_add_unsigned(w)).min(width as i32);
    let y1 = (y.saturating_add_unsigned(h)).min(height as i32);
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let block = block.max(2) as i32;
    let mut row = y0;
    while row < y1 {
        let bh = block.min(y1 - row);
        let mut col = x0;
        while col < x1 {
            let bw = block.min(x1 - col);
            let color = average_buf(data, width, col, row, col + bw, row + bh);
            for py in row..row + bh {
                for px in col..col + bw {
                    let i = ((py as u32 * width + px as u32) * 4) as usize;
                    data[i..i + 4].copy_from_slice(&color);
                }
            }
            col += bw;
        }
        row += bh;
    }
}

fn average_buf(data: &[u8], width: u32, x0: i32, y0: i32, x1: i32, y1: i32) -> [u8; 4] {
    let mut sum = [0u64; 4];
    let mut n = 0u64;
    for y in y0..y1 {
        for x in x0..x1 {
            let i = ((y as u32 * width + x as u32) * 4) as usize;
            sum[0] += data[i] as u64;
            sum[1] += data[i + 1] as u64;
            sum[2] += data[i + 2] as u64;
            sum[3] += data[i + 3] as u64;
            n += 1;
        }
    }
    if n == 0 {
        return [0, 0, 0, 255];
    }
    [
        (sum[0] / n) as u8,
        (sum[1] / n) as u8,
        (sum[2] / n) as u8,
        (sum[3] / n) as u8,
    ]
}

fn average_rgba(image: &RgbaImage, x0: i32, y0: i32, x1: i32, y1: i32) -> [u8; 4] {
    let w = image.width() as i32;
    let h = image.height() as i32;
    let x0 = x0.clamp(0, w) as usize;
    let y0 = y0.clamp(0, h) as usize;
    let x1 = x1.clamp(x0 as i32, w) as usize;
    let y1 = y1.clamp(y0 as i32, h) as usize;
    let cols = x1 - x0;
    let rows = y1 - y0;
    if cols == 0 || rows == 0 {
        return [0, 0, 0, 255];
    }
    let stride = w as usize * 4;
    let raw = image.as_raw();
    let mut sum = [0u64; 4];
    for y in y0..y1 {
        let start = y * stride + x0 * 4;
        let (pixels, _) = raw[start..start + cols * 4].as_chunks::<4>();
        for p in pixels {
            sum[0] += u64::from(p[0]);
            sum[1] += u64::from(p[1]);
            sum[2] += u64::from(p[2]);
            sum[3] += u64::from(p[3]);
        }
    }
    let n = (cols * rows) as u64;
    [
        (sum[0] / n) as u8,
        (sum[1] / n) as u8,
        (sum[2] / n) as u8,
        (sum[3] / n) as u8,
    ]
}
