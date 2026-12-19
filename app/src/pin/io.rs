//! Loading pinned image files from disk (including HDR history PNGs).

use std::{
    fs::File,
    io::{Read as _, Seek as _, SeekFrom},
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{Context as _, Result, bail};
use gpui_kit::{App, AppContext as _};
use snapit_capture::{DiskImage, ImageSource};

use crate::controller::{Captured, Controller};

use super::open;

/// Pin an image file, e.g. from history. The history index carries the HDR bit,
/// while callers that only have a path retain the old metadata-based detection.
pub fn open_file(path: PathBuf, scale: f32, cx: &mut App) {
    open_file_inner(path, scale, None, cx);
}

pub(crate) fn open_file_with_hdr(path: PathBuf, scale: f32, hdr: bool, cx: &mut App) {
    open_file_inner(path, scale, Some(hdr), cx);
}

fn open_file_inner(path: PathBuf, scale: f32, hdr: Option<bool>, cx: &mut App) {
    let load = cx.background_spawn(async move {
        let context = || t!("pin.read_failed", path = path.display()).to_string();
        let hdr = match hdr {
            Some(hdr) => hdr,
            None => png_has_hdr_cicp(&path).with_context(context)?,
        };
        if hdr {
            let png = Arc::new(std::fs::read(&path).with_context(context)?);
            match snapit_capture::decode_hdr_png_preview(&png) {
                Ok(Some(preview)) => {
                    log::info!(
                        "pin history: HDR PNG -> SDR preview {}x{}",
                        preview.width(),
                        preview.height()
                    );
                    let preview = Arc::new(preview);
                    let captured = Captured::frozen(png, preview.clone(), scale, true);
                    let image = Arc::new(ImageSource::Memory(preview));
                    Ok((captured, image))
                }
                Ok(None) => load_disk_pin(&path, scale).with_context(context),
                Err(err) => Err(err).with_context(context),
            }
        } else {
            load_disk_pin(&path, scale).with_context(context)
        }
    });
    cx.spawn(async move |cx| {
        let loaded = load.await;
        cx.update(|cx| match loaded {
            Ok((captured, image)) => open(captured, image, None, cx),
            Err(err) => Controller::global(cx)
                .update(cx, |controller, cx| controller.fail(format!("{err:#}"), cx)),
        })
    })
    .detach();
}

fn load_disk_pin(path: &Path, scale: f32) -> Result<(Captured, Arc<ImageSource>)> {
    let disk = Arc::new(DiskImage::from_png(path)?);
    log::info!(
        "pin history: SDR PNG -> disk image {}x{}",
        disk.width(),
        disk.height()
    );
    let image = Arc::new(ImageSource::Disk(disk));
    let captured = Captured::from_parts(image.clone(), None, scale, None, Default::default());
    Ok((captured, image))
}

/// Inspect only PNG metadata so ordinary history files never need to be read
/// into memory merely to discover whether they use SnapIt's HDR cICP profile.
pub(crate) fn png_has_hdr_cicp(path: &Path) -> Result<bool> {
    let mut file = File::open(path)?;
    let mut signature = [0u8; 8];
    file.read_exact(&mut signature)?;
    if signature != [137, 80, 78, 71, 13, 10, 26, 10] {
        bail!("invalid PNG signature");
    }
    loop {
        let mut header = [0u8; 8];
        file.read_exact(&mut header)
            .context("PNG ended before its chunk header")?;
        let len = u32::from_be_bytes(header[..4].try_into().expect("four bytes"));
        let kind = &header[4..];
        if kind == b"cICP" {
            if len != 4 {
                return Ok(false);
            }
            let mut cicp = [0u8; 4];
            file.read_exact(&mut cicp)?;
            let mut crc = [0u8; 4];
            file.read_exact(&mut crc)?;
            return Ok(cicp == [9, 16, 0, 1]);
        }
        if kind == b"IDAT" || kind == b"IEND" {
            return Ok(false);
        }
        file.seek(SeekFrom::Current(i64::from(len) + 4))?;
    }
}
