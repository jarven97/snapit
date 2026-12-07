//! The container half of the HDR signalling.
//!
//! Media Foundation's MPEG-4 muxer may omit `colr`, and the HEVC encoder may
//! leave the colour description out of the bitstream's VUI. The result can be a
//! Main10 PQ stream nothing can identify: a player defaults to BT.709 gamma,
//! shows it as a dark, washed-out SDR clip and never asks the display to switch
//! modes. The finished file is inspected and tagged by hand when necessary.
//!
//! Only the tail of the file is rewritten. The writer puts `mdat` before
//! `moov`, so a box inserted inside `moov` moves no sample data and the
//! absolute chunk offsets in `stco` stay correct — which is why [`insert`]
//! refuses a file laid out any other way.
//!
//! Media Foundation exposes no supported way to reserve a container box or
//! atomically splice metadata in place. Publication therefore uses a sibling
//! copy followed by `ReplaceFileW`. `CopyFileExW` performs the large immutable
//! prefix copy in the OS; only the small metadata tail passes through Rust.

use std::{
    fs::{File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
};

use anyhow::{Context as _, Result, anyhow, bail};
#[cfg(target_os = "windows")]
use windows::Win32::Foundation::ERROR_ALREADY_EXISTS;

/// The colour signalling of a `colr` box of type `nclx` (ISO/IEC 23001-8):
/// three code tables plus the sample range.
pub(crate) struct Nclx {
    pub(crate) primaries: u16,
    pub(crate) transfer: u16,
    pub(crate) matrix: u16,
    /// `false` for the video range the 10-bit encoder is told to write.
    pub(crate) full_range: bool,
}

impl Nclx {
    /// HDR10 as this pipeline encodes it: BT.2020 primaries, ST 2084 PQ, the
    /// BT.2020 non-constant-luminance matrix, samples in the 64..940 range.
    pub(crate) const HDR10: Nclx = Nclx {
        primaries: 9,
        transfer: 16,
        matrix: 9,
        full_range: false,
    };

    fn box_bytes(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(19);
        bytes.extend_from_slice(&[0, 0, 0, 19]);
        bytes.extend_from_slice(b"colrnclx");
        bytes.extend_from_slice(&self.primaries.to_be_bytes());
        bytes.extend_from_slice(&self.transfer.to_be_bytes());
        bytes.extend_from_slice(&self.matrix.to_be_bytes());
        bytes.push(u8::from(self.full_range) << 7);
        bytes
    }
}

/// A box in a buffer: header start, contents start, end, and header length
/// (16 when a 32-bit `size` of 1 is followed by a 64-bit `largesize`).
struct Found {
    start: usize,
    payload: usize,
    end: usize,
    header: usize,
}

impl Found {
    fn fourcc(&self, bytes: &[u8]) -> Option<[u8; 4]> {
        let start = self.start.checked_add(4)?;
        let end = self.start.checked_add(8)?;
        bytes.get(start..end)?.try_into().ok()
    }
}

/// The video sample entry plus every box enclosing it, in the order a size
/// rewrite needs them.
#[derive(Debug)]
struct Entry {
    payload: usize,
    end: usize,
    ancestors: Vec<usize>,
}

/// The 78 bytes a `VisualSampleEntry` puts between its header and its children.
const VISUAL_ENTRY_BASE: usize = 78;

/// Add the `colr` box to the video sample entry of a finished file. The frames
/// are already encoded by the time this runs, so the caller logs a failure and
/// keeps the recording rather than discarding it over metadata.
pub(crate) fn insert(path: &Path, colour: &Nclx) -> Result<()> {
    let mut file =
        File::open(path).with_context(|| format!("failed to reopen {}", path.display()))?;
    let length = usize::try_from(file.metadata()?.len()).context("file size")?;

    // The top-level walk reads one header at a time; `mdat` can be gigabytes.
    let mut at = 0usize;
    let (mut mdat, mut moov) = (None, None);
    while at < length {
        let remaining = length - at;
        file.seek(SeekFrom::Start(at as u64))?;
        let mut header = [0u8; 16];
        file.read_exact(&mut header[..8])?;
        let raw = u32::from_be_bytes([header[0], header[1], header[2], header[3]]);
        let header_len = if raw == 1 {
            file.read_exact(&mut header[8..16])?;
            16
        } else {
            8
        };
        let size = resolve_stream_header(&header[..header_len], remaining)
            .ok_or_else(|| anyhow!("malformed box header at {at}"))?;
        match header[4..8] {
            [b'm', b'd', b'a', b't'] => mdat = Some(at),
            [b'm', b'o', b'o', b'v'] => moov = Some((at, size.header, size.end)),
            _ => {}
        }
        // `end` is relative to the header just read, since the walk resolves
        // each box in a buffer of its own.
        at = at
            .checked_add(size.end)
            .ok_or_else(|| anyhow!("box end overflow at {at}"))?;
    }
    let (moov_at, moov_header, moov_end) = moov.ok_or_else(|| anyhow!("no moov box"))?;
    // Chunk offsets are absolute, so inserting ahead of the sample data would
    // silently move every frame.
    if !matches!(mdat, Some(mdat) if mdat < moov_at) {
        bail!("the sample data does not precede the metadata; leaving the file alone");
    }

    // Everything from `moov` on is metadata, small enough to patch in memory,
    // and with the moov at offset 0 of it the walk needs no file offsets. The
    // trailing boxes a writer may add after it shift right with the patch.
    let tail_len = length
        .checked_sub(moov_at)
        .ok_or_else(|| anyhow!("moov offset exceeds file size"))?;
    let mut tail = vec![0u8; tail_len];
    file.seek(SeekFrom::Start(moov_at as u64))?;
    file.read_exact(&mut tail)?;

    let entry = video_sample_entry(&tail, moov_header, moov_end)?;
    let base = entry.payload;
    let existing = child(&tail, base, entry.end, b"colr");
    let (insert_at, replaced) = match &existing {
        Some(found) => (found.start, found.end - found.start),
        None => (base, 0),
    };
    let added = colour.box_bytes();
    if replaced == added.len() && tags(&tail, insert_at, colour) {
        return Ok(());
    }

    let splice_end = insert_at
        .checked_add(replaced)
        .filter(|end| *end <= tail.len())
        .ok_or_else(|| anyhow!("colour insertion range is outside the sample entry"))?;
    let before = tail.len();
    tail.splice(insert_at..splice_end, added);
    let delta = tail.len() as i64 - before as i64;
    for start in entry.ancestors {
        patch_ancestor_size(&mut tail, start, delta)?;
    }

    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty());
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let temporary_path = loop {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let candidate = parent.unwrap_or(Path::new(".")).join(format!(
            ".{name}.{}.{}.colr.tmp",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        // FAIL_IF_EXISTS reserves the destination atomically inside the copy;
        // probing with create_new and deleting first would introduce a race.
        match copy_file(path, &candidate) {
            Ok(()) => break candidate,
            Err(err) if already_exists(&err) => {
                continue;
            }
            Err(err) => {
                let _ = std::fs::remove_file(&candidate);
                return Err(err).with_context(|| "failed to copy the recording for colour tagging");
            }
        }
    };
    let result = (|| {
        let mut temporary = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&temporary_path)
            .context("failed to reopen the colour-tag patch")?;
        temporary.seek(SeekFrom::Start(moov_at as u64))?;
        temporary.write_all(&tail)?;
        let patched_length = temporary.stream_position()?;
        temporary.set_len(patched_length)?;
        temporary.sync_all()?;
        drop(temporary);
        drop(file);
        replace_file(path, &temporary_path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary_path);
    }
    result
}

fn patch_ancestor_size(bytes: &mut [u8], start: usize, delta: i64) -> Result<()> {
    let size_end = start
        .checked_add(4)
        .ok_or_else(|| anyhow!("box size offset overflow at {start}"))?;
    let raw = u32::from_be_bytes(
        bytes
            .get(start..size_end)
            .ok_or_else(|| anyhow!("no box header at {start}"))?
            .try_into()
            .map_err(|_| anyhow!("no box header at {start}"))?,
    );
    if raw == 0 {
        // A zero-sized box extends to its parent's end; growing the parent
        // grows this box without changing its header.
        return Ok(());
    }
    if raw == 1 {
        let at = start
            .checked_add(8)
            .ok_or_else(|| anyhow!("large box size offset overflow at {start}"))?;
        let end = at
            .checked_add(8)
            .ok_or_else(|| anyhow!("large box size range overflow at {start}"))?;
        let large = u64::from_be_bytes(
            bytes
                .get(at..end)
                .ok_or_else(|| anyhow!("no large box size at {start}"))?
                .try_into()
                .map_err(|_| anyhow!("no large box size at {start}"))?,
        );
        let patched = large
            .checked_add_signed(delta)
            .filter(|size| *size >= 16)
            .ok_or_else(|| anyhow!("the metadata no longer fits a 64-bit box size"))?;
        bytes
            .get_mut(at..end)
            .ok_or_else(|| anyhow!("no large box size at {start}"))?
            .copy_from_slice(&patched.to_be_bytes());
    } else {
        let patched = i64::from(raw)
            .checked_add(delta)
            .and_then(|size| u32::try_from(size).ok())
            .filter(|size| *size >= 8)
            .ok_or_else(|| anyhow!("the metadata no longer fits a 32-bit box size"))?;
        bytes
            .get_mut(start..size_end)
            .ok_or_else(|| anyhow!("no box header at {start}"))?
            .copy_from_slice(&patched.to_be_bytes());
    }
    Ok(())
}

#[cfg(target_os = "windows")]
fn already_exists(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::AlreadyExists
        || error.raw_os_error() == Some(ERROR_ALREADY_EXISTS.0 as i32)
}

#[cfg(not(target_os = "windows"))]
fn already_exists(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::AlreadyExists
}

#[cfg(target_os = "windows")]
fn copy_file(source: &Path, temporary: &Path) -> std::io::Result<()> {
    use windows::{
        Win32::Storage::FileSystem::{COPY_FILE_FAIL_IF_EXISTS, CopyFileExW},
        core::HSTRING,
    };
    // SAFETY: Both `HSTRING` paths are NUL-terminated UTF-16 strings alive for
    // the duration of the synchronous Win32 call.
    unsafe {
        CopyFileExW(
            &HSTRING::from(source.as_os_str()),
            &HSTRING::from(temporary.as_os_str()),
            None,
            None,
            None,
            COPY_FILE_FAIL_IF_EXISTS,
        )?;
    }
    Ok(())
}

// The parser and splice tests run on every host. Production only calls these
// portable counterparts from the test-only module inclusion on non-Windows.
#[cfg(not(target_os = "windows"))]
fn copy_file(source: &Path, temporary: &Path) -> std::io::Result<()> {
    let mut input = File::open(source)?;
    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(temporary)?;
    std::io::copy(&mut input, &mut output)?;
    output.sync_all()?;
    Ok(())
}

#[cfg(target_os = "windows")]
fn replace_file(path: &Path, temporary: &Path) -> Result<()> {
    use windows::{
        Win32::Storage::FileSystem::{REPLACEFILE_WRITE_THROUGH, ReplaceFileW},
        core::HSTRING,
    };
    // SAFETY: Both `HSTRING` paths are NUL-terminated UTF-16 strings alive for
    // the duration of the synchronous Win32 call.
    unsafe {
        ReplaceFileW(
            &HSTRING::from(path.as_os_str()),
            &HSTRING::from(temporary.as_os_str()),
            None,
            REPLACEFILE_WRITE_THROUGH,
            None,
            None,
        )?;
    }
    Ok(())
}

#[cfg(not(target_os = "windows"))]
fn replace_file(path: &Path, temporary: &Path) -> Result<()> {
    std::fs::rename(temporary, path)?;
    Ok(())
}

/// The `colr` box's own values, read back so a second pass changes nothing.
fn tags(bytes: &[u8], at: usize, colour: &Nclx) -> bool {
    let Some(start) = at.checked_add(8) else {
        return false;
    };
    let Some(end) = start.checked_add(11) else {
        return false;
    };
    let Some(payload) = bytes.get(start..end) else {
        return false;
    };
    payload[..4] == *b"nclx"
        && u16::from_be_bytes([payload[4], payload[5]]) == colour.primaries
        && u16::from_be_bytes([payload[6], payload[7]]) == colour.transfer
        && u16::from_be_bytes([payload[8], payload[9]]) == colour.matrix
        // The range is the top bit; the seven below it are reserved as zero.
        && payload[10] == (u8::from(colour.full_range) << 7)
}

/// Walk `moov` down to the codec's sample entry the way a demuxer finds it.
fn video_sample_entry(bytes: &[u8], moov_header: usize, moov_end: usize) -> Result<Entry> {
    if !matches!(moov_header, 8 | 16) || moov_header >= moov_end || moov_end > bytes.len() {
        bail!(
            "invalid moov bounds: header={moov_header}, end={moov_end}, len={}",
            bytes.len()
        );
    }
    let mut ancestors = vec![0];
    let mut parent = Found {
        start: 0,
        payload: moov_header,
        end: moov_end,
        header: moov_header,
    };
    for fourcc in [b"trak", b"mdia", b"minf", b"stbl"] {
        let name = String::from_utf8_lossy(fourcc).into_owned();
        parent = child(bytes, parent.payload, parent.end, fourcc)
            .ok_or_else(|| anyhow!("no {name} box"))?;
        ancestors.push(parent.start);
    }
    let mut stsd =
        child(bytes, parent.payload, parent.end, b"stsd").ok_or_else(|| anyhow!("no stsd box"))?;
    ancestors.push(stsd.start);
    // A `SampleTableBox` is a full box: version and flags, then an entry count.
    let entries_at = stsd
        .payload
        .checked_add(8)
        .filter(|end| *end <= stsd.end)
        .ok_or_else(|| anyhow!("stsd is too short for its full-box header and entry count"))?;
    let count_at = stsd
        .payload
        .checked_add(4)
        .ok_or_else(|| anyhow!("stsd entry count offset overflow"))?;
    let count = u32::from_be_bytes(
        bytes
            .get(count_at..entries_at)
            .ok_or_else(|| anyhow!("stsd has no entry count"))?
            .try_into()
            .map_err(|_| anyhow!("stsd has no entry count"))?,
    );
    if count == 0 {
        bail!("stsd contains no video sample entry");
    }
    stsd.payload = entries_at;
    for fourcc in [b"hvc1", b"hev1", b"avc1", b"avc3"] {
        if let Some(found) = child(bytes, stsd.payload, stsd.end, fourcc) {
            ancestors.push(found.start);
            let payload = found
                .start
                .checked_add(found.header)
                .and_then(|start| start.checked_add(VISUAL_ENTRY_BASE))
                .filter(|payload| *payload <= found.end)
                .ok_or_else(|| anyhow!("video sample entry is shorter than its 78-byte base"))?;
            return Ok(Entry {
                payload,
                end: found.end,
                ancestors,
            });
        }
    }
    bail!("no video sample entry to tag")
}

/// The first box of this type in `[start, end)`. A malformed preceding box is
/// rejected rather than clamped or skipped, so a broken size cannot make the
/// walk accept bytes outside their parent.
fn child(bytes: &[u8], start: usize, end: usize, fourcc: &[u8; 4]) -> Option<Found> {
    if start > end || start > bytes.len() || end > bytes.len() {
        return None;
    }
    let mut at = start;
    while at < end {
        let found = resolve(bytes, at, end)?;
        if found.fourcc(bytes) == Some(*fourcc) {
            return Some(found);
        }
        at = found.end;
    }
    None
}

/// Resolve a top-level header read from the stream. Unlike [`resolve`], the
/// box payload need not be in `header`; its declared extent is checked against
/// `remaining`, which is the file length from this box's start.
fn resolve_stream_header(header: &[u8], remaining: usize) -> Option<Found> {
    if header.len() < 8 {
        return None;
    }
    let raw = u32::from_be_bytes(header[..4].try_into().ok()?);
    let header_len = if raw == 1 { 16 } else { 8 };
    if header.len() != header_len || remaining < header_len {
        return None;
    }
    let size = if raw == 1 {
        usize::try_from(u64::from_be_bytes(header[8..16].try_into().ok()?)).ok()?
    } else if raw == 0 {
        // A zero-size box extends to EOF, including an empty final box.
        return Some(Found {
            start: 0,
            payload: header_len,
            end: remaining,
            header: header_len,
        });
    } else {
        raw as usize
    };
    if size < header_len {
        return None;
    }
    let end = 0usize.checked_add(size)?;
    if end > remaining {
        return None;
    }
    Some(Found {
        start: 0,
        payload: header_len,
        end,
        header: header_len,
    })
}

/// Parse one box header without clamping it to its parent. Every box must have
/// a complete header and stay inside its parent; empty boxes are legal, and a
/// zero-sized child extends to the parent's end.
fn resolve(bytes: &[u8], at: usize, end: usize) -> Option<Found> {
    if at > end || end > bytes.len() {
        return None;
    }
    let size_end = at.checked_add(4)?;
    let raw = u32::from_be_bytes(bytes.get(at..size_end)?.try_into().ok()?) as usize;
    let (size, header) = if raw == 1 {
        let large_at = at.checked_add(8)?;
        let large_end = at.checked_add(16)?;
        if large_end > end {
            return None;
        }
        let large = u64::from_be_bytes(bytes.get(large_at..large_end)?.try_into().ok()?);
        (usize::try_from(large).ok()?, 16)
    } else {
        (raw, 8)
    };
    if raw != 0 && size < header {
        return None;
    }
    let payload = at.checked_add(header)?;
    let box_end = if raw == 0 { end } else { at.checked_add(size)? };
    if box_end > end || box_end < payload {
        return None;
    }
    Some(Found {
        start: at,
        payload,
        end: box_end,
        header,
    })
}


#[cfg(test)]
mod tests;
