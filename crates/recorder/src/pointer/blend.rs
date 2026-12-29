//! SDR/HDR pixel blending for click effects and Windows cursor bitmaps.

#[cfg(any(target_os = "windows", test))]
use snapit_capture::RgbaImage;

pub(super) fn needs_pointer_redraw(
    active_clicks: usize,
    last_click_count: usize,
    cursor_changed: bool,
    cursor_shown: bool,
) -> bool {
    active_clicks > 0 || last_click_count > 0 || cursor_changed || cursor_shown
}

pub(super) fn blend_pixel(pixel: &mut image::Rgba<u8>, color: [u8; 3], alpha: f64) {
    let background_alpha = f64::from(pixel.0[3]) / 255.0;
    let output_alpha = alpha + background_alpha * (1.0 - alpha);
    if output_alpha <= 0.0 {
        return;
    }
    for (foreground, background) in color.iter().zip(pixel.0.iter_mut().take(3)) {
        let foreground = f64::from(*foreground) * alpha;
        let background_value = f64::from(*background) * background_alpha * (1.0 - alpha);
        *background = ((foreground + background_value) / output_alpha).round() as u8;
    }
    pixel.0[3] = (output_alpha * 255.0).round() as u8;
}

pub(super) fn srgb_to_linear(channel: u8) -> f32 {
    let value = f32::from(channel) / 255.0;
    if value <= 0.04045 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

pub(super) fn blend_hdr_pixel(width: u32, raw: &mut [u8], x: u32, y: u32, color: [f32; 3], alpha: f64) {
    let base = (y as usize * width as usize + x as usize) * 6;
    let alpha = alpha as f32;
    for (channel, sample) in raw[base..base + 6]
        .as_chunks_mut::<2>()
        .0
        .iter_mut()
        .enumerate()
    {
        let background = f16_to_f32(u16::from_le_bytes([sample[0], sample[1]]));
        let value = color[channel] * alpha + background * (1.0 - alpha);
        sample.copy_from_slice(&f32_to_f16_bits(value).to_le_bytes());
    }
}

fn f16_to_f32(bits: u16) -> f32 {
    let sign = u32::from(bits & 0x8000) << 16;
    let exponent = ((bits >> 10) & 0x1f) as i32;
    let mantissa = u32::from(bits & 0x03ff);
    match exponent {
        0 => f32::from_bits(sign) * (mantissa as f32) / 16_777_216.0,
        31 => f32::from_bits(sign | 0x7f80_0000 | (mantissa << 13)),
        _ => f32::from_bits(sign | ((exponent + 112) as u32) << 23 | (mantissa << 13)),
    }
}

fn f32_to_f16_bits(value: f32) -> u16 {
    let bits = value.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exponent = ((bits >> 23) & 0xff) as i32 - 127 + 15;
    let mantissa = bits & 0x007f_ffff;
    if exponent >= 31 {
        sign | 0x7c00
    } else if exponent <= 0 {
        sign
    } else {
        sign | ((exponent as u16) << 10) | ((mantissa >> 13) as u16)
    }
}

#[cfg(any(target_os = "windows", test))]
pub(super) fn blend_cursor(image: &mut RgbaImage, cursor: &RgbaImage, left: i64, top: i64) -> bool {
    let mut drawn = false;
    for y in 0..cursor.height() as i64 {
        let target_y = top + y;
        if !(0..image.height() as i64).contains(&target_y) {
            continue;
        }
        for x in 0..cursor.width() as i64 {
            let target_x = left + x;
            if !(0..image.width() as i64).contains(&target_x) {
                continue;
            }
            let source = cursor.get_pixel(x as u32, y as u32);
            if source.0[3] == 0 {
                continue;
            }
            blend_pixel(
                image.get_pixel_mut(target_x as u32, target_y as u32),
                [source.0[0], source.0[1], source.0[2]],
                f64::from(source.0[3]) / 255.0,
            );
            drawn = true;
        }
    }
    drawn
}

#[cfg(target_os = "windows")]
pub(super) fn blend_cursor_hdr(
    width: u32,
    height: u32,
    raw: &mut [u8],
    cursor: &RgbaImage,
    left: i64,
    top: i64,
    white_scale: f32,
) -> bool {
    let mut drawn = false;
    for y in 0..cursor.height() as i64 {
        let target_y = top + y;
        if !(0..height as i64).contains(&target_y) {
            continue;
        }
        for x in 0..cursor.width() as i64 {
            let target_x = left + x;
            if !(0..width as i64).contains(&target_x) {
                continue;
            }
            let source = cursor.get_pixel(x as u32, y as u32);
            if source.0[3] == 0 {
                continue;
            }
            let color = [
                srgb_to_linear(source.0[0]) * white_scale,
                srgb_to_linear(source.0[1]) * white_scale,
                srgb_to_linear(source.0[2]) * white_scale,
            ];
            blend_hdr_pixel(
                width,
                raw,
                target_x as u32,
                target_y as u32,
                color,
                f64::from(source.0[3]) / 255.0,
            );
            drawn = true;
        }
    }
    drawn
}

#[cfg(any(target_os = "windows", test))]
pub(super) fn checked_dib_size(width: i32, height: i32) -> Option<usize> {
    let width = usize::try_from(width).ok()?;
    let height = usize::try_from(height).ok()?;
    let bytes = width.checked_mul(4)?.checked_mul(height)?;
    // GDI's section size is a DWORD; do not truncate a large cursor before
    // passing it to CreateDIBSection or constructing the pixel slice.
    u32::try_from(bytes).ok().map(|bytes| bytes as usize)
}

#[cfg(target_os = "windows")]
pub(super) fn windows_cursor_image(handle: isize) -> Option<(RgbaImage, (f64, f64))> {
    use std::mem::{size_of, zeroed};
    use windows::Win32::{
        Foundation::HANDLE,
        Graphics::Gdi::{
            BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection,
            DIB_RGB_COLORS, DeleteDC, DeleteObject, GetObjectW, HBITMAP, HDC, HGDIOBJ,
            SelectObject,
        },
        UI::WindowsAndMessaging::{DI_NORMAL, DrawIconEx, GetIconInfo, HICON, ICONINFO},
    };

    // Every GDI allocation in this function has one owner. In particular, an
    // invalid DIB pointer or an early SelectObject failure cannot leak the icon
    // bitmaps or DC through a hand-written cleanup branch.
    struct CursorGdiResources {
        color: Option<HBITMAP>,
        mask: Option<HBITMAP>,
        dc: Option<HDC>,
        bitmap: Option<HBITMAP>,
        previous: Option<HGDIOBJ>,
    }

    impl Drop for CursorGdiResources {
        fn drop(&mut self) {
            // SAFETY: Each stored GDI handle is owned exclusively by this guard
            // and released in reverse acquisition order.
            unsafe {
                if let (Some(dc), Some(previous)) = (self.dc, self.previous) {
                    SelectObject(dc, previous);
                }
                if let Some(bitmap) = self.bitmap {
                    let _ = DeleteObject(bitmap.into());
                }
                if let Some(dc) = self.dc {
                    let _ = DeleteDC(dc);
                }
                if let Some(color) = self.color {
                    let _ = DeleteObject(color.into());
                }
                if let Some(mask) = self.mask {
                    let _ = DeleteObject(mask.into());
                }
            }
        }
    }

    // SAFETY: All GDI objects returned by Win32 are immediately registered in
    // `CursorGdiResources` for deterministic cleanup, and DIB slices never
    // overlap the `DrawIconEx` call that mutates the DIB through `dc`.
    unsafe {
        let mut icon = ICONINFO::default();
        GetIconInfo(HICON(handle as *mut _), &mut icon).ok()?;
        let mut resources = CursorGdiResources {
            color: Some(icon.hbmColor),
            mask: Some(icon.hbmMask),
            dc: None,
            bitmap: None,
            previous: None,
        };
        let mut mask = BITMAP::default();
        if GetObjectW(
            resources.mask?.into(),
            size_of::<BITMAP>() as i32,
            Some((&mut mask as *mut BITMAP).cast()),
        ) == 0
        {
            return None;
        }
        let width = mask.bmWidth.max(1);
        // For monochrome cursors (null hbmColor), Win32 packs both AND and XOR
        // masks vertically into hbmMask so its bitmap height is 2x the cursor height.
        let raw_height = if icon.hbmColor.is_invalid() && mask.bmHeight >= 2 {
            mask.bmHeight / 2
        } else {
            mask.bmHeight
        };
        let height = raw_height.max(1);
        let byte_len = checked_dib_size(width, height)?;
        let dc = CreateCompatibleDC(None);
        if dc.is_invalid() {
            return None;
        }
        resources.dc = Some(dc);
        let mut bits = std::ptr::null_mut();
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..zeroed()
            },
            bmiColors: [zeroed()],
        };
        let bitmap = match CreateDIBSection(
            Some(dc),
            &info,
            DIB_RGB_COLORS,
            &mut bits,
            Some(HANDLE::default()),
            0,
        ) {
            Ok(bitmap) => bitmap,
            Err(_) => return None,
        };
        resources.bitmap = Some(bitmap);
        if bits.is_null() {
            log::warn!("CreateDIBSection returned a cursor bitmap with null bits");
            return None;
        }
        let previous = SelectObject(dc, bitmap.into());
        if previous.is_invalid() {
            return None;
        }
        resources.previous = Some(previous);
        // Zero the DIB before handing `dc` to `DrawIconEx`, dropping the
        // mutable slice before GDI mutates the backing memory.
        std::slice::from_raw_parts_mut(bits.cast::<u8>(), byte_len).fill(0);
        let result = DrawIconEx(
            HDC(dc.0),
            0,
            0,
            HICON(handle as *mut _),
            width,
            height,
            0,
            None,
            DI_NORMAL,
        );
        // Re-borrow as a shared slice only after `DrawIconEx` has finished.
        let bgra = std::slice::from_raw_parts(bits.cast::<u8>(), byte_len);
        let image = RgbaImage::from_fn(width as u32, height as u32, |x, y| {
            let pixel = &bgra[(y as usize * width as usize + x as usize) * 4..][..4];
            if result.is_ok() {
                image::Rgba([pixel[2], pixel[1], pixel[0], pixel[3]])
            } else {
                image::Rgba([0, 0, 0, 0])
            }
        });
        result
            .is_ok()
            .then_some((image, (f64::from(icon.xHotspot), f64::from(icon.yHotspot))))
    }
}

