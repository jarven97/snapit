//! Frozen display frames, BGRA conversion, display slots, and pixel color sampling.

use std::sync::Arc;

use anyhow::Result;
use gpui_kit::{Bounds, DisplayId, Pixels, Point, RenderImage, point, px, size};
use snapit_capture::{Region, RgbaImage, RgbaWarmer, Screenshot, WindowInfo};

use super::hover::{ElementQuery, region_bounds, snap_window_region, window_index_at};

/// One monitor's frozen frame, with a BGRA image ready for the overlay.
pub struct CapturedFrame {
    pub(super) shot: Screenshot,
    image: Arc<RenderImage>,
}

impl CapturedFrame {
    pub fn new(shot: Screenshot, image: Arc<RenderImage>) -> Self {
        Self { shot, image }
    }

    pub fn image(&self) -> &Arc<RenderImage> {
        &self.image
    }

}

/// Freeze every monitor. BGRA conversion happens before overlay windows map.
/// `hdr` comes from [`snapit_capture::hdr_candidates`], which needs the main
/// thread (AppKit).
pub fn capture_shots(hdr: &[u32]) -> Result<Vec<Screenshot>> {
    snapit_capture::capture_all(hdr)
}

/// GPUI renders BGRA, captures are RGBA.
pub fn render_image(rgba: &RgbaImage) -> Arc<RenderImage> {
    let (width, height) = rgba.dimensions();
    let src = rgba.as_raw();
    let mut dst: Vec<u8> = Vec::with_capacity(src.len());
    // SAFETY: `rgba_to_bgra_uninit` writes every byte of `spare[..src.len()]`.
    unsafe {
        rgba_to_bgra_uninit(src, &mut dst.spare_capacity_mut()[..src.len()]);
        dst.set_len(src.len());
    }
    let bgra = RgbaImage::from_raw(width, height, dst)
        .expect("BGRA buffer is the same length as the RGBA source");
    render_bgra(bgra)
}

pub fn render_bgra(bgra: RgbaImage) -> Arc<RenderImage> {
    Arc::new(RenderImage::new(vec![image::Frame::new(bgra)]))
}

struct SharedRenderImage(Arc<RenderImage>);

impl snapit_capture::SharedBgra for SharedRenderImage {
    fn dimensions(&self) -> (u32, u32) {
        let size = self.0.size(0);
        (size.width.0.max(0) as u32, size.height.0.max(0) as u32)
    }

    fn as_bgra_bytes(&self) -> &[u8] {
        self.0.as_bytes(0).unwrap_or(&[])
    }
}

/// Build a GPUI `RenderImage` for `shot`, transferring its BGRA pixels with
/// zero copy when capture already produced BGRA.
pub fn render_shot(shot: &mut Screenshot) -> Arc<RenderImage> {
    shot.share_bgra(|bgra| Arc::new(SharedRenderImage(render_bgra(bgra))))
        .map(|shared| Arc::clone(&shared.0))
        .unwrap_or_else(|| render_image(shot.image()))
}

#[cfg(test)]
pub(super) fn rgba_to_bgra(src: &[u8], dst: &mut [u8]) {
    debug_assert_eq!(src.len(), dst.len());
    debug_assert_eq!(src.len() % 4, 0);
    // SAFETY: `MaybeUninit<u8>` has the same layout as `u8` and we write every byte.
    let uninit = unsafe {
        std::slice::from_raw_parts_mut(
            dst.as_mut_ptr().cast::<std::mem::MaybeUninit<u8>>(),
            dst.len(),
        )
    };
    rgba_to_bgra_uninit(src, uninit);
}

fn rgba_to_bgra_uninit(src: &[u8], dst: &mut [std::mem::MaybeUninit<u8>]) {
    debug_assert_eq!(src.len(), dst.len());
    debug_assert_eq!(src.len() % 4, 0);
    // A 5K frame is ~60 MiB; walk it on a few threads so the overlay can map
    // as soon as the freeze is ready.
    const PARALLEL_AFTER: usize = 1024 * 1024;
    if src.len() < PARALLEL_AFTER {
        swap_rgba_bgra_uninit(src, dst);
        return;
    }
    let threads = std::thread::available_parallelism()
        .map(std::num::NonZeroUsize::get)
        .unwrap_or(4)
        .clamp(2, 8);
    let chunk_bytes = src.len().div_ceil(threads * 16) * 16;
    std::thread::scope(|scope| {
        let mut src_rest = src;
        let mut dst_rest = dst;
        while !src_rest.is_empty() {
            let take = chunk_bytes.min(src_rest.len());
            let (src_chunk, src_tail) = src_rest.split_at(take);
            let (dst_chunk, dst_tail) = dst_rest.split_at_mut(take);
            src_rest = src_tail;
            dst_rest = dst_tail;
            scope.spawn(move || swap_rgba_bgra_uninit(src_chunk, dst_chunk));
        }
    });
}

#[cfg(test)]
pub(super) fn swap_rgba_bgra_chunk(src: &[u8], dst: &mut [u8]) {
    // SAFETY: `MaybeUninit<u8>` has the same layout as `u8` and we write every byte.
    let uninit = unsafe {
        std::slice::from_raw_parts_mut(
            dst.as_mut_ptr().cast::<std::mem::MaybeUninit<u8>>(),
            dst.len(),
        )
    };
    swap_rgba_bgra_uninit(src, uninit);
}

fn swap_rgba_bgra_uninit(src: &[u8], dst: &mut [std::mem::MaybeUninit<u8>]) {
    debug_assert_eq!(src.len(), dst.len());
    let mut offset = 0usize;

    #[cfg(target_arch = "aarch64")]
    {
        use std::arch::aarch64::{uint8x16_t, vld1q_u8, vqtbl1q_u8, vst1q_u8};
        const SHUFFLE: [u8; 16] = [2, 1, 0, 3, 6, 5, 4, 7, 10, 9, 8, 11, 14, 13, 12, 15];
        let simd_len = src.len() & !15;
        // SAFETY: `aarch64` always supports NEON; pointers stay within `src`/`dst`
        // bounds (`offset + 16 <= simd_len <= len`).
        unsafe {
            let mask: uint8x16_t = vld1q_u8(SHUFFLE.as_ptr());
            let src_ptr = src.as_ptr();
            let dst_ptr = dst.as_mut_ptr().cast::<u8>();
            while offset < simd_len {
                let px = vld1q_u8(src_ptr.add(offset));
                let swapped = vqtbl1q_u8(px, mask);
                vst1q_u8(dst_ptr.add(offset), swapped);
                offset += 16;
            }
        }
    }

    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    if std::is_x86_feature_detected!("ssse3") {
        // SAFETY: Runtime feature check confirmed SSSE3 support; pointers stay in bounds.
        offset = unsafe { swap_rgba_bgra_ssse3(src, dst) };
    }

    let (src_pixels, _) = src[offset..].as_chunks::<4>();
    let (dst_pixels, _) = dst[offset..].as_chunks_mut::<4>();
    for (from, to) in src_pixels.iter().zip(dst_pixels) {
        to[0].write(from[2]);
        to[1].write(from[1]);
        to[2].write(from[0]);
        to[3].write(from[3]);
    }
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[target_feature(enable = "ssse3")]
unsafe fn swap_rgba_bgra_ssse3(src: &[u8], dst: &mut [std::mem::MaybeUninit<u8>]) -> usize {
    #[cfg(target_arch = "x86")]
    use std::arch::x86::{__m128i, _mm_loadu_si128, _mm_setr_epi8, _mm_shuffle_epi8, _mm_storeu_si128};
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64::{
        __m128i, _mm_loadu_si128, _mm_setr_epi8, _mm_shuffle_epi8, _mm_storeu_si128,
    };

    let mask = _mm_setr_epi8(2, 1, 0, 3, 6, 5, 4, 7, 10, 9, 8, 11, 14, 13, 12, 15);
    let simd_len = src.len() & !15;
    let src_ptr = src.as_ptr();
    let dst_ptr = dst.as_mut_ptr().cast::<u8>();
    let mut offset = 0usize;
    while offset < simd_len {
        // SAFETY: `offset + 16 <= simd_len <= src.len() == dst.len()`; unaligned loads/stores.
        unsafe {
            let px = _mm_loadu_si128(src_ptr.add(offset).cast::<__m128i>());
            let swapped = _mm_shuffle_epi8(px, mask);
            _mm_storeu_si128(dst_ptr.add(offset).cast::<__m128i>(), swapped);
        }
        offset += 16;
    }
    offset
}

/// One overlay window, placed before the freeze so window creation overlaps
/// the capture. Its frame is filled in when the freeze lands.
#[derive(Clone, Copy)]
pub struct SessionSlot {
    display_id: Option<DisplayId>,
    /// Display bounds in the coordinate space GPUI uses for window bounds.
    bounds: Bounds<Pixels>,
}

impl SessionSlot {
    pub fn new(display_id: Option<DisplayId>, bounds: Bounds<Pixels>) -> Self {
        Self { display_id, bounds }
    }

    pub fn display_id(&self) -> Option<DisplayId> {
        self.display_id
    }

    pub fn bounds(&self) -> Bounds<Pixels> {
        self.bounds
    }

    pub(super) fn matches(&self, monitor_id: u32) -> bool {
        self.display_id
            .is_some_and(|id| u64::from(id) as u32 == monitor_id)
    }
}

/// A frame placed on a GPUI display.
pub struct SessionFrame {
    pub(super) frame: CapturedFrame,
    display_id: Option<DisplayId>,
    /// Display bounds in the coordinate space GPUI uses for window bounds.
    display_bounds: Bounds<Pixels>,
    /// On-screen windows at freeze time, monitor-relative, front-to-back.
    windows: Vec<WindowInfo>,
}

impl SessionFrame {
    pub(super) fn new(frame: CapturedFrame, slot: &SessionSlot) -> Self {
        Self {
            windows: frame.shot.windows().to_vec(),
            frame,
            display_id: slot.display_id,
            display_bounds: slot.bounds,
        }
    }

    pub fn image(&self) -> &Arc<RenderImage> {
        self.frame.image()
    }

    pub fn warm_rgba_task(&self) -> Option<RgbaWarmer> {
        self.frame.shot.warm_rgba_task()
    }

    pub fn display_id(&self) -> Option<DisplayId> {
        self.display_id
    }

    pub fn display_bounds(&self) -> Bounds<Pixels> {
        self.display_bounds
    }

    /// Global virtual-desktop bounds of this display in logical overlay pixels.
    /// GPUI's `PlatformDisplay::bounds()` reports a `(0, 0)` origin on macOS,
    /// so we take the real desktop origin from `MonitorInfo`.
    pub fn desktop_bounds(&self) -> Bounds<Pixels> {
        let monitor = self.frame.shot.monitor();
        let factor = self.units_per_px().max(0.01);
        let origin = if cfg!(target_os = "macos") {
            point(px(monitor.x as f32), px(monitor.y as f32))
        } else if self.display_bounds.origin.x != px(0.) || self.display_bounds.origin.y != px(0.) {
            self.display_bounds.origin
        } else {
            point(px(monitor.x as f32 / factor), px(monitor.y as f32 / factor))
        };
        Bounds::new(origin, self.display_bounds.size)
    }

    pub fn monitor_id(&self) -> u32 {
        self.frame.shot.monitor().id
    }

    #[cfg(target_os = "windows")]
    pub fn monitor_physical_rect(&self) -> (i32, i32, i32, i32) {
        let monitor = self.frame.shot.monitor();
        (monitor.x, monitor.y, monitor.width as i32, monitor.height as i32)
    }

    /// Monitor units (see `snapit_capture`) per logical window pixel.
    fn units_per_px(&self) -> f32 {
        let width = self.display_bounds.size.width.as_f32();
        if width <= 0.0 {
            return 1.0;
        }
        self.frame.shot.monitor().width as f32 / width
    }

    pub fn to_region(&self, bounds: Bounds<Pixels>) -> Region {
        let factor = self.units_per_px();
        Region::new(
            bounds.origin.x.as_f32(),
            bounds.origin.y.as_f32(),
            bounds.size.width.as_f32(),
            bounds.size.height.as_f32(),
        )
        .scaled(factor)
    }

    pub fn physical_size(&self, bounds: Bounds<Pixels>) -> (u32, u32) {
        let scale = self.physical_scale();
        (
            (bounds.size.width.as_f32() * scale).round() as u32,
            (bounds.size.height.as_f32() * scale).round() as u32,
        )
    }

    /// Physical pixels per logical overlay pixel.
    pub fn physical_scale(&self) -> f32 {
        self.units_per_px() * self.frame.shot.pixels_per_unit()
    }

    /// The frontmost window under a window-local point, in logical px.
    pub fn window_at(&self, position: Point<Pixels>) -> Option<(WindowInfo, Bounds<Pixels>)> {
        self.window_at_detailed(position)
            .map(|(window, bounds, _)| (window, bounds))
    }

    /// The frontmost single OS window under `position` when it maps cleanly to
    /// one native window handle (not a merged multi-window fullscreen browser).
    pub fn single_window_at(&self, position: Point<Pixels>) -> Option<(WindowInfo, Bounds<Pixels>)> {
        let (window, bounds, single) = self.window_at_detailed(position)?;
        (single && window.id != 0).then_some((window, bounds))
    }

    fn window_at_detailed(
        &self,
        position: Point<Pixels>,
    ) -> Option<(WindowInfo, Bounds<Pixels>, bool)> {
        let index = window_index_at(&self.windows, self.units_per_px(), position)?;
        let base = self.windows[index];
        let mut window = base;
        let units = self.units_per_px();
        let display = size(
            px(self.display_bounds.size.width.as_f32() * units),
            px(self.display_bounds.size.height.as_f32() * units),
        );
        window.region = snap_window_region(&self.windows, display, index);
        let single = window.region == base.region;
        let bounds = region_bounds(
            window.region,
            0.0,
            0.0,
            self.units_per_px(),
            self.display_bounds.size,
        )?;
        Some((window, bounds, single))
    }

    /// Everything an accessibility lookup needs, detached from the frozen
    /// frame so it can run on the background executor.
    pub(super) fn element_query(&self, window: WindowInfo, position: Point<Pixels>) -> Option<ElementQuery> {
        let factor = self.units_per_px();
        if factor <= 0.0 {
            return None;
        }
        let monitor = self.frame.shot.monitor();
        let x = monitor.x as f32 + position.x.as_f32() * factor;
        let y = monitor.y as f32 + position.y.as_f32() * factor;
        // Accessibility rectangles are global, but the snapshot's window list
        // is monitor-relative; hand the platform a global copy so its
        // "still inside the window" check matches on every display.
        let global = WindowInfo::new(
            Region::new(
                window.region.x + monitor.x as f32,
                window.region.y + monitor.y as f32,
                window.region.width,
                window.region.height,
            ),
            window.id,
            window.pid,
        );
        Some(ElementQuery {
            window: global,
            offset: (monitor.x as f32, monitor.y as f32),
            factor,
            display: (
                self.display_bounds.size.width.as_f32() * factor,
                self.display_bounds.size.height.as_f32() * factor,
            ),
            position: (x, y),
        })
    }
}

/// Physical-pixel block around the cursor, for the color magnifier.
#[derive(Clone, Debug)]
pub struct ColorSample {
    /// `side × side` cells, row-major, `0xRRGGBB`.
    pub cells: Vec<u32>,
    /// The pixel directly under the cursor.
    pub center: u32,
}

impl SessionFrame {
    /// Sample a `side × side` block of physical pixels around a window-local
    /// point, clamped to the frame edges.
    pub fn color_sample(&self, position: Point<Pixels>, side: u32) -> Option<ColorSample> {
        let image = self.frame.shot.image();
        let scale = self.physical_scale();
        if side == 0
            || image.width() == 0
            || image.height() == 0
            || !scale.is_finite()
            || scale <= 0.0
        {
            return None;
        }
        let x = (position.x.as_f32() * scale).round() as i64;
        let y = (position.y.as_f32() * scale).round() as i64;
        Some(sample_block(image, x, y, side))
    }
}

/// RGBA pixels are read straight from the frame buffer; alpha is ignored
/// because frozen screenshots are opaque.
pub(super) fn sample_block(image: &RgbaImage, x: i64, y: i64, side: u32) -> ColorSample {
    let (width, height) = image.dimensions();
    let raw = image.as_raw();
    let half = (side / 2) as i64;
    let mut cells = Vec::with_capacity((side * side) as usize);
    for row in 0..side as i64 {
        for col in 0..side as i64 {
            let px = (x - half + col).clamp(0, width as i64 - 1) as usize;
            let py = (y - half + row).clamp(0, height as i64 - 1) as usize;
            let at = (py * width as usize + px) * 4;
            cells.push(((raw[at] as u32) << 16) | ((raw[at + 1] as u32) << 8) | raw[at + 2] as u32);
        }
    }
    let center = cells[(half * side as i64 + half) as usize];
    ColorSample { cells, center }
}

