//! Cropping, multi-region compositing, mosaic crop keys, and HDR export.

use gpui_kit::{Bounds, Pixels, point, px, size};
use snapit_capture::{HdrImage, RgbaImage};

use super::CaptureSession;
use super::frame::SessionFrame;
use super::selection::Selection;

/// A Shift collection combined into one selection when Shift is released.
/// Regions keep their on-screen positions on a transparent canvas, so the
/// image is what Copy / Save / Pin export; the gaps stay transparent.
pub(super) struct Composed {
    /// The collected regions, so pressing Shift again re-opens the collection.
    pub(super) regions: Vec<Selection>,
    pub(super) image: RgbaImage,
    /// Union of the regions on screen, in overlay-local logical px.
    pub(super) bounds: Bounds<Pixels>,
    pub(super) scale: f32,
}

/// Identifies the pixels [`CaptureSession::crop_selection`] cuts. A mosaic needs
/// those pixels on every painted frame, so the overlay caches one crop per key
/// instead of cutting a full-screen screenshot again (milliseconds) each time.
/// Bounds are quantised to a thousandth of a pixel: any resize lands on a new
/// key, so a stale crop can never be shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CropKey {
    /// `None` for a combined (composited) selection, which has its own image.
    frame_ix: Option<usize>,
    bounds: [i64; 4],
}

impl CropKey {
    fn new(frame_ix: Option<usize>, bounds: Bounds<Pixels>) -> Self {
        let quantise = |value: Pixels| (f64::from(value.as_f32()) * 1000.0).round() as i64;
        Self {
            frame_ix,
            bounds: [
                quantise(bounds.origin.x),
                quantise(bounds.origin.y),
                quantise(bounds.size.width),
                quantise(bounds.size.height),
            ],
        }
    }

    /// A cheap value that changes with the pixels behind this key. The mosaic
    /// block cache compares it so a new region never reuses the colours
    /// sampled from the old one.
    pub fn stamp(self) -> u64 {
        let mut hash = match self.frame_ix {
            Some(ix) => ix as u64,
            None => u64::MAX,
        };
        for value in self.bounds {
            hash = (hash ^ value as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
            hash ^= hash >> 29;
        }
        hash
    }
}

impl CaptureSession {
    pub fn selected_frame(&self) -> Option<(&SessionFrame, Bounds<Pixels>)> {
        let selection = self.committed_selection()?;
        Some((
            self.frames.get(selection.frame_ix)?.as_ref()?,
            selection.bounds(),
        ))
    }

    fn frames_of<'a>(
        &'a self,
        selections: &[Selection],
    ) -> Vec<(&'a SessionFrame, Bounds<Pixels>)> {
        selections
            .iter()
            .filter_map(|selection| {
                Some((
                    self.frames.get(selection.frame_ix)?.as_ref()?,
                    selection.bounds(),
                ))
            })
            .collect()
    }

    /// Crops a single selection that spans 2+ displays onto one transparent
    /// canvas at the highest intersecting display's `physical_scale`.
    pub(super) fn crop_cross_display(&self, selection: Selection) -> Option<(RgbaImage, Bounds<Pixels>, f32)> {
        let bounds = selection.bounds();
        let mut pieces = Vec::new();
        let mut target_scale = 0.0_f32;
        for (ix, slot) in self.frames.iter().enumerate() {
            let Some(frame) = slot.as_ref() else {
                continue;
            };
            let Some(local) = self.selection_bounds_in_frame(selection, ix) else {
                continue;
            };
            let fw = frame.display_bounds().size.width.as_f32();
            let fh = frame.display_bounds().size.height.as_f32();
            let left = local.origin.x.as_f32().clamp(0.0, fw);
            let top = local.origin.y.as_f32().clamp(0.0, fh);
            let right = (local.origin.x.as_f32() + local.size.width.as_f32()).clamp(0.0, fw);
            let bottom = (local.origin.y.as_f32() + local.size.height.as_f32()).clamp(0.0, fh);
            if right - left < 0.5 || bottom - top < 0.5 {
                continue;
            }
            let inter = Bounds::new(point(px(left), px(top)), size(px(right - left), px(bottom - top)));
            let ox = left - local.origin.x.as_f32();
            let oy = top - local.origin.y.as_f32();
            target_scale = target_scale.max(frame.physical_scale());
            pieces.push((frame, inter, ox, oy));
        }
        if pieces.is_empty() {
            return None;
        }
        let target_scale = if target_scale > 0.0 { target_scale } else { 1.0 };
        let canvas_w = (bounds.size.width.as_f32() * target_scale).round().max(1.0) as u32;
        let canvas_h = (bounds.size.height.as_f32() * target_scale).round().max(1.0) as u32;
        let mut canvas = RgbaImage::from_pixel(canvas_w, canvas_h, image::Rgba([0, 0, 0, 0]));
        for (frame, inter, ox, oy) in pieces {
            let Some(mut sub) = frame.frame.shot.crop(frame.to_region(inter)) else {
                continue;
            };
            let dst_w = (inter.size.width.as_f32() * target_scale).round().max(1.0) as u32;
            let dst_h = (inter.size.height.as_f32() * target_scale).round().max(1.0) as u32;
            if sub.width() != dst_w || sub.height() != dst_h {
                sub = image::imageops::resize(&sub, dst_w, dst_h, image::imageops::FilterType::Lanczos3);
            }
            let dx = (ox * target_scale).round() as i64;
            let dy = (oy * target_scale).round() as i64;
            image::imageops::replace(&mut canvas, &sub, dx, dy);
        }
        Some((canvas, bounds, target_scale))
    }

    fn cross_display_pixel_dimensions(&self, selection: Selection) -> Option<(u32, u32, f32)> {
        let bounds = selection.bounds();
        let mut target_scale = 0.0_f32;
        for (ix, slot) in self.frames.iter().enumerate() {
            if let Some(frame) = slot.as_ref()
                && self.selection_bounds_in_frame(selection, ix).is_some()
            {
                target_scale = target_scale.max(frame.physical_scale());
            }
        }
        let scale = if target_scale > 0.0 { target_scale } else { 1.0 };
        let w = (bounds.size.width.as_f32() * scale).round().max(1.0) as u32;
        let h = (bounds.size.height.as_f32() * scale).round().max(1.0) as u32;
        Some((w, h, scale))
    }

    /// The active region only, for the annotation canvas. A combined
    /// selection uses its already-composited image.
    pub fn crop_selection(&self) -> Option<RgbaImage> {
        if let Some(composed) = &self.composed {
            return Some(composed.image.clone());
        }
        if self.is_cross_display_selection() {
            return self.crop_cross_display(self.committed_selection()?).map(|(img, _, _)| img);
        }
        let (frame, bounds) = self.selected_frame()?;
        frame.frame.shot.crop(frame.to_region(bounds))
    }

    /// What [`Self::crop_selection`] would return right now, without the
    /// pixels: a mosaic needs the source image on every painted frame, so the
    /// overlay keeps one crop per key instead of cutting a full-screen
    /// screenshot again (milliseconds) on each of them.
    pub fn crop_key(&self) -> Option<CropKey> {
        if let Some(composed) = &self.composed {
            return Some(CropKey::new(None, composed.bounds));
        }
        let selection = self.committed_selection()?;
        Some(CropKey::new(Some(selection.frame_ix), selection.bounds()))
    }

    /// Physical pixel `(width, height)` and maximum physical scale that
    /// [`Self::crop_selections`] produces, without copying pixels.
    pub fn selection_pixel_dimensions(&self) -> Option<(u32, u32, f32)> {
        if let Some(composed) = &self.composed {
            let (width, height) = composed.image.dimensions();
            return Some((width, height, composed.scale));
        }
        if self.is_cross_display_selection() {
            return self.cross_display_pixel_dimensions(self.committed_selection()?);
        }
        let regions = self.frames_of(&self.committed_selections());
        let (first_frame, first_bounds) = *regions.first()?;
        if regions.len() == 1 {
            let (width, height) = first_frame
                .frame
                .shot
                .crop_dimensions(first_frame.to_region(first_bounds))?;
            return Some((width, height, first_frame.physical_scale()));
        }
        if regions
            .iter()
            .all(|(frame, _)| frame.monitor_id() == first_frame.monitor_id())
        {
            let scale = first_frame.physical_scale();
            let scale_safe = if scale > 0.0 { scale } else { 1.0 };
            let mut min_x = f32::INFINITY;
            let mut min_y = f32::INFINITY;
            let mut max_w = 0_u32;
            let mut max_h = 0_u32;
            for &(_, bounds) in &regions {
                min_x = min_x.min(bounds.origin.x.as_f32());
                min_y = min_y.min(bounds.origin.y.as_f32());
            }
            for (frame, bounds) in regions {
                let (w, h) = frame.frame.shot.crop_dimensions(frame.to_region(bounds))?;
                let ox = ((bounds.origin.x.as_f32() - min_x) * scale_safe)
                    .round()
                    .max(0.0) as u32;
                let oy = ((bounds.origin.y.as_f32() - min_y) * scale_safe)
                    .round()
                    .max(0.0) as u32;
                max_w = max_w.max(ox + w);
                max_h = max_h.max(oy + h);
            }
            return Some((max_w.max(1), max_h.max(1), scale));
        }
        let mut max_w = 0_u32;
        let mut total_h = 0_u32;
        let mut scale = 0.1_f32;
        for (frame, bounds) in regions {
            let (w, h) = frame.frame.shot.crop_dimensions(frame.to_region(bounds))?;
            max_w = max_w.max(w);
            total_h = total_h.saturating_add(h);
            scale = scale.max(frame.physical_scale());
        }
        Some((max_w.max(1), total_h.max(1), scale))
    }

    /// Crop every committed region onto one image. Regions on the same display
    /// keep their on-screen positions over a transparent canvas; regions on
    /// different displays cannot share a coordinate space and are stitched
    /// vertically instead. The logical bounds drive pin placement; the explicit
    /// maximum source scale keeps annotation and watermark geometry uniform.
    pub fn crop_selections(&self) -> Option<(RgbaImage, Bounds<Pixels>, f32)> {
        if let Some(composed) = &self.composed {
            return Some((composed.image.clone(), composed.bounds, composed.scale));
        }
        if self.is_cross_display_selection() {
            return self.crop_cross_display(self.committed_selection()?);
        }
        let regions = self.frames_of(&self.committed_selections());
        let (first_frame, first_bounds) = *regions.first()?;
        if regions.len() == 1 {
            return Some((
                first_frame
                    .frame
                    .shot
                    .crop(first_frame.to_region(first_bounds))?,
                first_bounds,
                first_frame.physical_scale(),
            ));
        }
        if regions
            .iter()
            .all(|(frame, _)| frame.monitor_id() == first_frame.monitor_id())
        {
            let scale = first_frame.physical_scale();
            let mut crops = Vec::with_capacity(regions.len());
            for (frame, bounds) in regions {
                crops.push((bounds, frame.frame.shot.crop(frame.to_region(bounds))?));
            }
            let (image, bounds) = compose_at_positions(crops, scale);
            return Some((image, bounds, scale));
        }
        let mut images = Vec::with_capacity(regions.len());
        let (mut width, mut height) = (0.0_f32, 0.0_f32);
        let mut scale = 0.1_f32;
        for (frame, bounds) in regions {
            images.push(frame.frame.shot.crop(frame.to_region(bounds))?);
            width = width.max(bounds.size.width.as_f32());
            height += bounds.size.height.as_f32();
            scale = scale.max(frame.physical_scale());
        }
        let bounds = Bounds::new(point(px(0.), px(0.)), size(px(width), px(height)));
        Some((stitch_vertical(images), bounds, scale))
    }

    /// HDR pixels for Save, when they represent one uncombined source region.
    pub fn export_hdr(&self) -> Option<HdrImage> {
        if self.composed.is_some() || !self.extra_selections.is_empty() || self.is_cross_display_selection() {
            log::info!("HDR export declined: combined, multi-region, or cross-display selection");
            return None;
        }
        let Some((frame, bounds)) = self.selected_frame() else {
            log::info!("HDR export declined: no selected frame");
            return None;
        };
        let region = frame.to_region(bounds);
        let result = frame.frame.shot.crop_hdr(region);
        log::info!(
            "HDR export: crop region={region:?} -> {}",
            result
                .as_ref()
                .map(|hdr| format!("{}x{}", hdr.width(), hdr.height()))
                .unwrap_or_else(|| "no HDR frame in this shot".into())
        );
        result
    }
}

/// Stack crops top to bottom on a transparent canvas wide enough for the widest.
pub(super) fn stitch_vertical(images: Vec<RgbaImage>) -> RgbaImage {
    let width = images
        .iter()
        .map(RgbaImage::width)
        .max()
        .unwrap_or(1)
        .max(1);
    let height = images.iter().map(RgbaImage::height).sum::<u32>().max(1);
    let mut out = RgbaImage::from_pixel(width, height, image::Rgba([0, 0, 0, 0]));
    let mut y = 0;
    for image in &images {
        image::imageops::replace(&mut out, image, 0, i64::from(y));
        y += image.height();
    }
    out
}

/// Composite crops onto one transparent canvas at their original on-screen
/// positions, cropping the result to the regions' bounding box.
pub(super) fn compose_at_positions(
    crops: Vec<(Bounds<Pixels>, RgbaImage)>,
    scale: f32,
) -> (RgbaImage, Bounds<Pixels>) {
    let scale = if scale > 0.0 { scale } else { 1.0 };
    let origin = crops
        .iter()
        .fold(None::<(f32, f32)>, |acc, (bounds, _)| {
            let x = bounds.origin.x.as_f32();
            let y = bounds.origin.y.as_f32();
            Some(acc.map_or((x, y), |(ox, oy)| (ox.min(x), oy.min(y))))
        })
        .unwrap_or((0.0, 0.0));
    let mut placed = Vec::with_capacity(crops.len());
    let (mut width, mut height) = (0_u32, 0_u32);
    for (bounds, image) in crops {
        let x = ((bounds.origin.x.as_f32() - origin.0) * scale)
            .round()
            .max(0.0) as u32;
        let y = ((bounds.origin.y.as_f32() - origin.1) * scale)
            .round()
            .max(0.0) as u32;
        width = width.max(x.saturating_add(image.width()));
        height = height.max(y.saturating_add(image.height()));
        placed.push((image, x, y));
    }
    let (width, height) = (width.max(1), height.max(1));
    let mut out = RgbaImage::from_pixel(width, height, image::Rgba([0, 0, 0, 0]));
    for (image, x, y) in placed {
        image::imageops::replace(&mut out, &image, i64::from(x), i64::from(y));
    }
    let bounds = Bounds::new(
        point(px(0.), px(0.)),
        size(px(width as f32 / scale), px(height as f32 / scale)),
    );
    (out, bounds)
}

