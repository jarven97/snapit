use super::*;
use crate::{RecordFormat, video::hdr::synth_solid};

#[test]
fn mp4_writer_attributes_set_explicit_mpeg4_container_and_hardware_flag() {
    let _com = ComSession::new().expect("COM init");
    let _mf = MfSession::new().expect("MF init");

    let sdr_attrs = create_mp4_writer_attributes(false).expect("SDR attributes");
    let container = unsafe { sdr_attrs.GetGUID(&MF_TRANSCODE_CONTAINERTYPE) }
        .expect("explicit MPEG-4 container GUID for .mp4.part paths");
    assert_eq!(container, MFTranscodeContainerType_MPEG4);
    assert!(
        unsafe { sdr_attrs.GetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS) }.is_err(),
        "SDR sink should not force hardware transforms"
    );

    let hdr_attrs = create_mp4_writer_attributes(true).expect("HDR attributes");
    let hdr_container = unsafe { hdr_attrs.GetGUID(&MF_TRANSCODE_CONTAINERTYPE) }
        .expect("explicit MPEG-4 container GUID for HDR .mp4.part paths");
    assert_eq!(hdr_container, MFTranscodeContainerType_MPEG4);
    assert_eq!(
        unsafe { hdr_attrs.GetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS) }
            .expect("HDR hardware transform flag"),
        1
    );
}

#[test]
fn closing_samples_end_at_the_requested_timestamp() {
    let (hold, ticks) = closing_sample(Duration::ZERO, Duration::from_secs(1), 666_667)
        .expect("a closing sample");
    assert_eq!(hold, Duration::from_millis(999));
    assert_eq!(
        hold + Duration::from_nanos(ticks as u64 * 100),
        Duration::from_secs(1)
    );

    let (hold, ticks) = closing_sample(
        Duration::from_millis(100),
        Duration::from_micros(100_500),
        666_667,
    )
    .expect("a short closing sample");
    assert!(hold > Duration::from_millis(100));
    assert_eq!(
        hold + Duration::from_nanos(ticks as u64 * 100),
        Duration::from_micros(100_500)
    );
    assert!(closing_sample(Duration::from_secs(1), Duration::from_secs(1), 666_667).is_none());
}

/// Encode synthetic extended-range frames through the real sink writer and
/// read the container back. The frames are built by hand, so this checks
/// the HEVC path on a machine whose display can only capture SDR. Run it
/// with `cargo test -p snapit-recorder hdr_sink -- --ignored`, then play
/// the file it names.
#[test]
#[ignore = "encodes with the machine's HEVC encoder and writes a file"]
fn main10_sink_writes_an_hdr10_container() {
    let path = std::env::temp_dir().join("snapit-main10-test.mp4");
    let _ = std::fs::remove_file(&path);
    let options = RecordOptions::default()
        .with_format(RecordFormat::Mp4)
        .with_fps(15)
        .with_hdr(true);
    // A hard cut between colours each frame, so the encoder has real
    // motion to encode rather than one infinite-length P frame.
    let colours = [[1.0, 1.0, 1.0], [4.0, 0.0, 0.0], [0.0, 4.0, 0.0]];
    let (width, height) = (320, 200);
    let first = FrameData::Hdr(Arc::new(
        synth_solid(width, height, colours[0], 80.0).with_sdr_white(200.0),
    ));
    let mut sink = open(&path, &options, &first).expect("mp4 sink");

    for (index, colour) in colours.into_iter().cycle().take(10).enumerate() {
        let frame = if index == 5 {
            // Exercise promotion through the real Media Foundation sink.
            FrameData::Sdr(Arc::new(RgbaImage::from_pixel(
                width,
                height,
                image::Rgba([255, 255, 255, 255]),
            )))
        } else {
            FrameData::Hdr(Arc::new(
                synth_solid(width, height, colour, 80.0).with_sdr_white(200.0),
            ))
        };
        sink.push(frame, Duration::from_millis(index as u64 * 66))
            .expect("push");
    }
    sink.finish(Duration::from_millis(700)).expect("finalize");

    let bytes = std::fs::read(&path).expect("the encoder wrote nothing");
    println!("{}: {} bytes", path.display(), bytes.len());
    assert!(
        bytes.len() > 1024,
        "a 10-frame clip cannot be {} bytes",
        bytes.len()
    );
    let hvc = find(&bytes, b"hvcC").expect("no hvcC: the file is not HEVC");
    // configurationVersion, then profile_space (2 bits) | tier | profile_idc.
    assert_eq!(bytes[hvc + 5] & 0x7f, 2, "HEVC profile must be Main 10");

    // The container signalling, which is what makes a player switch the
    // panel to HDR mode instead of showing the PQ stream as dull SDR.
    let colr = find(&bytes, b"colrnclx").expect("no colr/nclx box in the file");
    let colour = &bytes[colr + 8..colr + 15];
    assert_eq!(
        colour,
        &[0x00, 0x09, 0x00, 0x10, 0x00, 0x09, 0x00],
        "expected BT.2020 primaries, PQ transfer, BT.2020 matrix, video range"
    );
    let moov = find(&bytes, b"moov").expect("no moov");
    assert!(
        (moov..moov + 64 * 1024).contains(&colr),
        "the box belongs in the moov"
    );
    let entry = find(&bytes, b"hvc1").expect("no hvc1 sample entry") - 4;
    let entry_size = u32::from_be_bytes(bytes[entry..entry + 4].try_into().unwrap()) as usize;
    let colr_box = colr - 4;
    assert!(
        entry <= colr_box && colr_box + 19 <= entry + entry_size,
        "the colour box must be inside the video sample entry"
    );
    // The sizes the patch grew must still walk the file to its exact end.
    let mut at = 0usize;
    while at + 8 <= bytes.len() {
        let size = u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
        assert!(size >= 8 && at + size <= bytes.len(), "bad box at {at}");
        println!(
            "{} {at}..{}",
            String::from_utf8_lossy(&bytes[at + 4..at + 8]),
            at + size
        );
        at += size;
    }
    assert_eq!(at, bytes.len(), "the top-level boxes do not tile the file");
}

fn find(bytes: &[u8], tag: &[u8]) -> Option<usize> {
    bytes.windows(tag.len()).position(|window| window == tag)
}
