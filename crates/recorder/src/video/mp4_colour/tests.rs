use std::sync::atomic::{AtomicU32, Ordering};

use super::*;

/// A file laid out the way the muxer writes one, its sample entry holding
/// the codec configuration and optionally a `colr` already.
fn sample_file(colr: Option<&[u8]>) -> Vec<u8> {
    let mut entry = vec![0u8; VISUAL_ENTRY_BASE];
    entry[24..26].copy_from_slice(&640u16.to_be_bytes());
    entry[26..28].copy_from_slice(&360u16.to_be_bytes());
    if let Some(colr) = colr {
        entry.extend_from_slice(colr);
    }
    entry.extend_from_slice(&box_of(b"hvcC", &[1, 2, 3]));
    let entry = box_of(b"hvc1", &entry);
    let mut body = vec![0, 0, 0, 0, 0, 0, 0, 1];
    body.extend_from_slice(&entry);
    let stsd = box_of(b"stsd", &body);
    let stbl = box_of(b"stbl", &stsd);
    let minf = box_of(b"minf", &stbl);
    let mdia = box_of(b"mdia", &minf);
    let trak = box_of(b"trak", &mdia);
    let mut moov = box_of(b"moov", &trak);
    moov.extend_from_slice(&box_of(b"free", b"x"));
    let mut file = box_of(b"ftyp", b"isom");
    file.extend_from_slice(&mdat(200));
    file.extend_from_slice(&moov);
    file
}

fn box_of(fourcc: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(8 + payload.len());
    bytes.extend_from_slice(&((8 + payload.len()) as u32).to_be_bytes());
    bytes.extend_from_slice(fourcc);
    bytes.extend_from_slice(payload);
    bytes
}

fn mdat(len: usize) -> Vec<u8> {
    let mut bytes = vec![0u8; len + 8];
    bytes[..4].copy_from_slice(&((len + 8) as u32).to_be_bytes());
    bytes[4..8].copy_from_slice(b"mdat");
    bytes[8..].fill(0x5a);
    bytes
}

fn patch_file(before: Vec<u8>, colour: &Nclx) -> Vec<u8> {
    // Tests run in parallel and share a process, so every call needs its
    // own file or one test reads another's half-written bytes.
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "snapit-colr-test-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("case.mp4");
    std::fs::write(&path, &before).unwrap();
    insert(&path, colour).unwrap();
    let after = std::fs::read(&path).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    after
}

/// Patch a synthetic file and read the result back.
fn roundtrip(colr: Option<Vec<u8>>, colour: &Nclx) -> (Vec<u8>, Vec<u8>) {
    let before = sample_file(colr.as_deref());
    let after = patch_file(before.clone(), colour);
    (before, after)
}

fn nclx_in(bytes: &[u8]) -> Option<(u16, u16, u16, u8)> {
    // The search lands on the `colr` fourcc, so the box starts four bytes
    // earlier and its `nclx` payload at `at + 8`.
    let at = bytes.windows(4).position(|w| w == b"colr")? - 4;
    let payload = bytes.get(at + 8..at + 19)?;
    Some((
        u16::from_be_bytes(payload[4..6].try_into().unwrap()),
        u16::from_be_bytes(payload[6..8].try_into().unwrap()),
        u16::from_be_bytes(payload[8..10].try_into().unwrap()),
        payload[10] >> 7,
    ))
}

fn position(bytes: &[u8], fourcc: &[u8; 4]) -> usize {
    bytes.windows(4).position(|w| w == fourcc).unwrap()
}

fn moov_with_stsd(stsd_payload: Vec<u8>) -> Vec<u8> {
    let stsd = box_of(b"stsd", &stsd_payload);
    let stbl = box_of(b"stbl", &stsd);
    let minf = box_of(b"minf", &stbl);
    let mdia = box_of(b"mdia", &minf);
    let trak = box_of(b"trak", &mdia);
    box_of(b"moov", &trak)
}

#[test]
fn malformed_box_headers_are_rejected_without_clamping() {
    let short = [0, 0, 0, 4, b'f', b'r', b'e', b'e'];
    assert!(resolve(&short, 0, short.len()).is_none());
    let empty = box_of(b"free", b"");
    assert_eq!(resolve(&empty, 0, empty.len()).unwrap().end, 8);
    assert_eq!(resolve_stream_header(&empty, empty.len()).unwrap().end, 8);

    let zero = [0, 0, 0, 0, b'f', b'r', b'e', b'e'];
    assert_eq!(resolve(&zero, 0, zero.len()).unwrap().end, 8);
    assert_eq!(resolve_stream_header(&zero, zero.len()).unwrap().end, 8);
    assert!(resolve_stream_header(&zero, 0).is_none());

    let mut overrun = box_of(b"free", b"x");
    overrun[..4].copy_from_slice(&100u32.to_be_bytes());
    assert!(resolve(&overrun, 0, overrun.len()).is_none());

    let truncated_large = [0, 0, 0, 1, b'f', b'r', b'e', b'e'];
    assert!(resolve(&truncated_large, 0, truncated_large.len()).is_none());
    assert!(resolve(&[0; 8], usize::MAX, usize::MAX).is_none());
}

#[test]
fn stsd_requires_a_complete_full_box_header() {
    let moov = moov_with_stsd(vec![0; 4]);
    let error = video_sample_entry(&moov, 8, moov.len()).unwrap_err();
    assert!(error.to_string().contains("full-box"));
}

#[test]
fn video_sample_entry_requires_its_visual_base_and_insertion_range() {
    let mut payload = vec![0; 8];
    payload[4..8].copy_from_slice(&1u32.to_be_bytes());
    payload.extend_from_slice(&box_of(b"hvc1", &[0; 76]));
    let moov = moov_with_stsd(payload);
    let error = video_sample_entry(&moov, 8, moov.len()).unwrap_err();
    assert!(error.to_string().contains("78-byte base"));
}

#[test]
fn ancestor_patch_rejects_truncated_headers_and_invalid_shrinks() {
    assert!(patch_ancestor_size(&mut [0; 3], 0, 1).is_err());
    let mut large = vec![0; 12];
    large[..4].copy_from_slice(&1u32.to_be_bytes());
    assert!(patch_ancestor_size(&mut large, 0, 1).is_err());
    let mut short = vec![0; 8];
    short[..4].copy_from_slice(&8u32.to_be_bytes());
    assert!(patch_ancestor_size(&mut short, 0, -1).is_err());
    assert!(!tags(&[0; 8], usize::MAX, &Nclx::HDR10));
}

#[test]
fn truncated_top_level_file_is_left_untouched() {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "snapit-colr-truncated-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("case.mp4");
    let mut file = sample_file(None);
    file.pop();
    std::fs::write(&path, &file).unwrap();
    assert!(insert(&path, &Nclx::HDR10).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), file);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn inserts_the_box_before_the_codec_configuration() {
    let (before, after) = roundtrip(None, &Nclx::HDR10);
    assert_eq!(nclx_in(&after), Some((9, 16, 9, 0)));
    assert!(
        position(&after, b"colr") < position(&after, b"hvcC"),
        "a colr after hvcC is out of spec order"
    );
    assert_eq!(after.len(), before.len() + 19);
    // The mdat is untouched, and so is everything ahead of the moov.
    let moov = position(&before, b"moov") - 4;
    assert_eq!(&after[..moov], &before[..moov]);
}

#[test]
fn every_enclosing_box_grows() {
    let (before, after) = roundtrip(None, &Nclx::HDR10);
    for fourcc in [
        b"moov", b"trak", b"mdia", b"minf", b"stbl", b"stsd", b"hvc1",
    ] {
        let was_at = position(&before, fourcc) - 4;
        let was = u32::from_be_bytes(before[was_at..was_at + 4].try_into().unwrap());
        let now_at = position(&after, fourcc) - 4;
        let now = u32::from_be_bytes(after[now_at..now_at + 4].try_into().unwrap());
        assert_eq!(
            now,
            was + 19,
            "{} did not grow to hold the box",
            String::from_utf8_lossy(fourcc)
        );
    }
    assert_fills(&after, 0, after.len());
}

/// Walk a box chain the way a demuxer does: every declared size must stay
/// inside its parent, and every container must be filled exactly by its
/// children — a size the patch forgot to grow shows up here.
fn assert_fills(bytes: &[u8], start: usize, end: usize) {
    let mut at = start;
    while at < end {
        assert!(at + 8 <= end, "truncated box header at {at}");
        let mut size = u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
        if size == 0 {
            size = end - at;
        } else if size == 1 {
            size = usize::try_from(u64::from_be_bytes(
                bytes[at + 8..at + 16].try_into().unwrap(),
            ))
            .unwrap();
        }
        assert!(size >= 8, "undersized box at {at}");
        assert!(at + size <= end, "the box at {at} overruns its parent");
        let fourcc: [u8; 4] = bytes[at + 4..at + 8].try_into().unwrap();
        match &fourcc {
            b"moov" | b"trak" | b"mdia" | b"minf" | b"stbl" => {
                assert_fills(bytes, at + 8, at + size);
            }
            // The sample description is a full box ahead of its entries.
            b"stsd" => assert_fills(bytes, at + 16, at + size),
            // A VisualSampleEntry's children follow its 78-byte base.
            b"hvc1" | b"hev1" | b"avc1" | b"avc3" => {
                assert_fills(bytes, at + 8 + VISUAL_ENTRY_BASE, at + size);
            }
            _ => {}
        }
        at += size;
    }
    assert_eq!(at, end, "the boxes stop at {at}, not {end}");
}

#[test]
fn a_second_pass_changes_nothing() {
    let (before, once) = roundtrip(None, &Nclx::HDR10);
    let at = position(&once, b"colr") - 4;
    let existing = once[at..at + 19].to_vec();
    let (twice_source, twice) = roundtrip(Some(existing), &Nclx::HDR10);
    assert_eq!(twice_source.len(), twice.len());
    assert_eq!(
        nclx_in(&twice),
        Some((9, 16, 9, 0)),
        "the tagged file must stay tagged"
    );
    assert_eq!(twice.len(), once.len(), "no second box was added");
    assert!(!before.is_empty());
}

#[test]
fn replaces_a_box_the_muxer_did_write() {
    let wrong = Nclx {
        primaries: 1,
        transfer: 1,
        matrix: 1,
        full_range: true,
    }
    .box_bytes();
    let (before, after) = roundtrip(Some(wrong), &Nclx::HDR10);
    assert_eq!(nclx_in(&after), Some((9, 16, 9, 0)));
    assert_eq!(after.len(), before.len(), "an equal swap moves nothing");
    assert_eq!(position(&after, b"colr"), position(&before, b"colr"));
}

#[test]
fn ancestor_sizes_support_both_header_widths() {
    let mut short = vec![0; 8];
    short[..4].copy_from_slice(&100u32.to_be_bytes());
    patch_ancestor_size(&mut short, 0, 19).unwrap();
    assert_eq!(u32::from_be_bytes(short[..4].try_into().unwrap()), 119);

    let mut large = vec![0; 16];
    large[..4].copy_from_slice(&1u32.to_be_bytes());
    large[8..16].copy_from_slice(&1000u64.to_be_bytes());
    patch_ancestor_size(&mut large, 0, 19).unwrap();
    assert_eq!(u64::from_be_bytes(large[8..16].try_into().unwrap()), 1019);

    let mut to_parent_end = vec![0; 8];
    patch_ancestor_size(&mut to_parent_end, 0, 19).unwrap();
    assert_eq!(to_parent_end[..4], [0; 4]);
}

#[test]
fn zero_sized_ancestors_extend_after_the_patch() {
    for fourcc in [b"moov", b"stsd"] {
        let before = sample_file(None);
        let at = position(&before, fourcc) - 4;
        let mut source = before.clone();
        source[at..at + 4].fill(0);
        let after = patch_file(source, &Nclx::HDR10);
        assert_eq!(after[at..at + 4], [0; 4]);
        assert_eq!(nclx_in(&after), Some((9, 16, 9, 0)));
        assert_fills(&after, 0, after.len());
    }
}

#[test]
fn empty_and_zero_sized_top_level_tail_boxes_are_accepted() {
    for tail in [
        box_of(b"free", b""),
        vec![0, 0, 0, 0, b'f', b'r', b'e', b'e'],
    ] {
        let before = sample_file(None);
        let mut source = before.clone();
        source.extend_from_slice(&tail);
        let after = patch_file(source, &Nclx::HDR10);
        assert_eq!(nclx_in(&after), Some((9, 16, 9, 0)));
        assert_fills(&after, 0, after.len());
    }
}

#[test]
fn refuses_a_file_the_sample_data_follows() {
    // The muxer's usual file, but with the metadata moved ahead of the
    // sample data. Inserting there would shift every absolute chunk offset.
    let before = sample_file(None);
    let mdat = position(&before, b"mdat") - 4;
    let moov = position(&before, b"moov") - 4;
    let mut file = before[..mdat].to_vec();
    file.extend_from_slice(&before[moov..]);
    file.extend_from_slice(&before[mdat..moov]);

    let dir = std::env::temp_dir().join(format!("snapit-colr-bad-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("case.mp4");
    std::fs::write(&path, &file).unwrap();
    let err = insert(&path, &Nclx::HDR10).unwrap_err();
    assert!(
        err.to_string().contains("sample data"),
        "unexpected error: {err:#}"
    );
    assert_eq!(std::fs::read(&path).unwrap(), file, "left untouched");
    let _ = std::fs::remove_dir_all(&dir);
}
