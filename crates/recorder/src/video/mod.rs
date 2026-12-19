//! MP4 encoding, one backend per platform.
//!
//! Each backend exposes `open`, which returns the recorder's `FrameSink` for
//! the frames it is handed — H.264 for 8-bit SDR, HEVC Main10 for the
//! extended-range frames an HDR display delivers — so the capture loop never
//! learns which encoder it is feeding.

use std::borrow::Cow;

#[cfg(any(target_os = "windows", test))]
use anyhow::Context as _;
use snapit_capture::RgbaImage;
pub(crate) use snapit_codec::scale::prepare;

use crate::RecordOptions;

mod hdr;

/// Media Foundation may omit the `colr` box, so the finished file needs its HDR
/// tagging inspected and added by hand when necessary. AVFoundation writes it
/// from `AVVideoColorPropertiesKey`.
#[cfg(any(target_os = "windows", test))]
mod mp4_colour;
#[cfg(target_os = "windows")]
pub(crate) use mp4_colour::Nclx;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub(crate) use macos::open;

#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "windows")]
pub(crate) use windows::open;

/// H.264 and HEVC subsample chroma by two, so their input must be even-sized.
pub(crate) fn prepare_video(frame: &RgbaImage, max_width: Option<u32>) -> Cow<'_, RgbaImage> {
    let scaled = prepare(frame, max_width);
    let (width, height) = scaled.dimensions();
    let (even_width, even_height) = (width & !1, height & !1);
    if (even_width, even_height) == (width, height) {
        return scaled;
    }
    Cow::Owned(
        image::imageops::crop_imm(scaled.as_ref(), 0, 0, even_width.max(2), even_height.max(2))
            .to_image(),
    )
}

/// Screen content needs enough headroom for small text and one-pixel edges.
pub(crate) fn bitrate(width: u32, height: u32, options: &RecordOptions) -> u32 {
    if let Some(kbps) = options.mp4_bitrate_kbps.filter(|value| *value > 0) {
        let bits = kbps.saturating_mul(1000);
        log::info!("MP4 target bitrate: {bits} bit/s (configured {kbps} Kbps)");
        return bits;
    }

    let pixels = width as f64 * height as f64;
    let quality = (options.quality.max(1) as f64) / 90.0;
    let bits = pixels * options.fps.max(1) as f64 * 0.1 * quality;
    let bits = bits.clamp(500_000.0, 50_000_000.0) as u32;
    log::info!(
        "MP4 target bitrate: {bits} bit/s (automatic, {width}x{height} at {} fps)",
        options.fps
    );
    bits
}

/// Checked Media Foundation buffer layout helpers. They are shared with the
/// host tests so malformed dimensions and lock sizes are exercised without a
/// Windows encoder or capture device.
#[cfg(any(target_os = "windows", test))]
pub(crate) fn checked_rgba_buffer_size(width: u32, height: u32) -> anyhow::Result<(usize, u32)> {
    let row_bytes = (width as usize)
        .checked_mul(4)
        .ok_or_else(|| anyhow::anyhow!("RGBA row size overflow"))?;
    let total = row_bytes
        .checked_mul(height as usize)
        .ok_or_else(|| anyhow::anyhow!("RGBA buffer size overflow"))?;
    let total = u32::try_from(total).context("RGBA buffer exceeds Media Foundation's u32 size")?;
    Ok((row_bytes, total))
}

#[cfg(any(target_os = "windows", test))]
pub(crate) fn checked_negative_rgba_stride(width: u32) -> anyhow::Result<u32> {
    let row_bytes = (width as usize)
        .checked_mul(4)
        .ok_or_else(|| anyhow::anyhow!("RGBA stride overflow"))?;
    let stride =
        i32::try_from(row_bytes).context("RGBA stride exceeds Media Foundation's signed stride")?;
    Ok(stride.wrapping_neg() as u32)
}

#[cfg(any(target_os = "windows", test))]
pub(crate) fn checked_padded_stride(
    width: u32,
    bytes_per_sample: usize,
    alignment: usize,
) -> anyhow::Result<u32> {
    if alignment == 0 {
        anyhow::bail!("row alignment must be positive");
    }
    let row = (width as usize)
        .checked_mul(bytes_per_sample)
        .ok_or_else(|| anyhow::anyhow!("row size overflow"))?;
    let padded = row
        .checked_add(alignment - 1)
        .and_then(|value| value.checked_div(alignment))
        .and_then(|value| value.checked_mul(alignment))
        .ok_or_else(|| anyhow::anyhow!("padded row size overflow"))?;
    u32::try_from(padded).context("padded row exceeds Media Foundation's u32 stride")
}

#[cfg(any(target_os = "windows", test))]
pub(crate) fn checked_p010_buffer_size(stride: usize, height: u32) -> anyhow::Result<u32> {
    let luma = stride
        .checked_mul(height as usize)
        .ok_or_else(|| anyhow::anyhow!("P010 luma size overflow"))?;
    let total = luma
        .checked_add(luma / 2)
        .ok_or_else(|| anyhow::anyhow!("P010 buffer size overflow"))?;
    u32::try_from(total).context("P010 buffer exceeds Media Foundation's u32 size")
}

#[cfg(any(target_os = "windows", test))]
pub(crate) fn validate_locked_buffer(max_bytes: u32, required_bytes: u32) -> anyhow::Result<()> {
    if max_bytes < required_bytes {
        anyhow::bail!(
            "Media Foundation locked {max_bytes} bytes, but the frame needs {required_bytes}"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(width: u32, height: u32) -> RgbaImage {
        RgbaImage::new(width, height)
    }

    #[test]
    fn media_foundation_buffer_sizes_are_checked() {
        assert_eq!(checked_rgba_buffer_size(2, 2).unwrap(), (8, 16));
        assert!(checked_rgba_buffer_size(u32::MAX, u32::MAX).is_err());
        assert_eq!(checked_negative_rgba_stride(2).unwrap(), (-8i32) as u32);
        assert!(checked_negative_rgba_stride(u32::MAX).is_err());
        assert_eq!(checked_padded_stride(320, 2, 64).unwrap(), 640);
        assert!(checked_padded_stride(u32::MAX, 2, 64).is_err());
        assert_eq!(checked_p010_buffer_size(640, 200).unwrap(), 192_000);
        assert!(checked_p010_buffer_size(usize::MAX, u32::MAX).is_err());
        assert!(validate_locked_buffer(16, 16).is_ok());
        assert!(validate_locked_buffer(15, 16).is_err());
    }

    #[test]
    fn downscaling_keeps_the_aspect_ratio() {
        let video = prepare_video(&frame(1800, 1000), Some(901)).into_owned();
        assert_eq!(video.dimensions(), (900, 500));
    }

    #[test]
    fn odd_sizes_are_preserved_for_animation_and_cropped_for_video() {
        let image = frame(1001, 501);
        assert_eq!(prepare(&image, None).dimensions(), (1001, 501));
        let cropped = prepare_video(&image, None).into_owned();
        assert_eq!(cropped.dimensions(), (1000, 500));
        let after_scale = prepare_video(&image, Some(501)).into_owned();
        assert_eq!(after_scale.dimensions(), (500, 250));
    }

    #[test]
    fn native_frame_rate_and_resolution_keep_text_headroom() {
        let options = RecordOptions::default().with_fps(30);
        assert_eq!(bitrate(1920, 1080, &options), 6_220_800);
        assert_eq!(bitrate(3840, 2160, &options), 24_883_200);
        assert_eq!(bitrate(5120, 2880, &options), 44_236_800);
        assert_eq!(bitrate(6144, 3456, &options), 50_000_000);
    }

    #[test]
    fn configured_bitrate_overrides_automatic_target() {
        let automatic = RecordOptions::default().with_fps(15);
        let zero = RecordOptions::default()
            .with_fps(15)
            .with_mp4_bitrate_kbps(Some(0));
        assert_eq!(bitrate(1920, 1080, &zero), bitrate(1920, 1080, &automatic));

        let configured = automatic.clone().with_mp4_bitrate_kbps(Some(12_345));
        for (width, height) in [(320, 240), (3840, 2160), (6144, 3456)] {
            assert_eq!(bitrate(width, height, &configured), 12_345_000);
        }

        let unlimited = configured.with_mp4_bitrate_kbps(Some(u32::MAX));
        assert_eq!(bitrate(1920, 1080, &unlimited), u32::MAX);
    }
}
