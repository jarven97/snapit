use super::*;

#[test]
fn rgba_to_rgb_drops_alpha_in_row_major_order() {
    let img = RgbaImage::from_raw(2, 1, vec![10, 20, 30, 255, 40, 50, 60, 128]).unwrap();
    assert_eq!(rgba_to_rgb(&img), vec![10, 20, 30, 40, 50, 60]);
}

#[test]
fn configure_options_caps_parallelism_and_batch_size() {
    let mut options = unsafe { std::mem::zeroed::<RpocrOptions>() };
    options.rec_parallelism = 12;
    options.rec_batch_size = 4;
    options.batch_preprocess_parallelism = 4;

    configure_options(&mut options, None);
    assert_eq!(options.model_type, RPOCR_MODEL_PPOCR);
    assert_eq!(options.use_cls, 0);
    assert!(options.cls_model.is_null());
    assert_eq!(options.rec_parallelism, MAX_REC_PARALLELISM);
    assert_eq!(options.rec_batch_size, MAX_REC_BATCH_SIZE);
    assert_eq!(
        options.batch_preprocess_parallelism,
        MAX_PREPROCESS_PARALLELISM
    );

    options.rec_parallelism = 0;
    options.rec_batch_size = -3;
    options.batch_preprocess_parallelism = 0;
    let cls = CString::new("/tmp/cls.onnx").unwrap();
    configure_options(&mut options, Some(&cls));
    assert_eq!(options.use_cls, 1);
    assert_eq!(options.cls_model, cls.as_ptr());
    assert_eq!(options.rec_parallelism, 1);
    assert_eq!(options.rec_batch_size, 1);
    assert_eq!(options.batch_preprocess_parallelism, 1);
}

#[test]
fn model_discovery_matches_canonical_and_versioned_names() {
    let dir = std::env::temp_dir().join(format!(
        "snapit-rapidocr-test-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    std::fs::write(dir.join("ch_PP-OCRv5_det_infer.onnx"), b"").unwrap();
    std::fs::write(dir.join("ch_PP-OCRv6_det_infer.onnx"), b"").unwrap();
    std::fs::write(dir.join("ch_PP-OCRv6_rec_infer.onnx"), b"").unwrap();
    std::fs::write(dir.join("ppocrv6_dict.txt"), b"a\nb\n").unwrap();

    let models = RapidOcrModels::discover(&dir).unwrap();
    assert_eq!(
        models.det.file_name().unwrap().to_str().unwrap(),
        "ch_PP-OCRv6_det_infer.onnx"
    );
    assert_eq!(
        models.rec.file_name().unwrap().to_str().unwrap(),
        "ch_PP-OCRv6_rec_infer.onnx"
    );
    assert_eq!(
        models.dict.file_name().unwrap().to_str().unwrap(),
        "ppocrv6_dict.txt"
    );
    assert!(models.cls.is_none());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn bundled_library_loads_and_initializes_options_struct() {
    let Some(triple) = vendor_target_dir() else {
        return;
    };
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../vendor/rapidocrlite")
        .join(triple)
        .join(library_filename());
    assert!(
        path.is_file(),
        "expected vendored RapidOCRLite library at {}",
        path.display()
    );

    let lib = RapidOcrLib::load_from(&path).expect("vendored library should load cleanly");
    let mut options = unsafe { std::mem::zeroed::<RpocrOptions>() };
    unsafe {
        (lib.options_init_ex)(&mut options, std::mem::size_of::<RpocrOptions>());
    }
    assert_eq!(
        options.struct_size as usize,
        std::mem::size_of::<RpocrOptions>(),
        "Rust RpocrOptions layout size must match C rpocr_options"
    );
    assert!(options.det_threshold > 0.0);
    assert!(options.rec_height > 0);
}

#[test]
fn vendored_models_create_engine_and_run_recognize() {
    let Some(_) = vendor_target_dir() else {
        return;
    };
    let models_dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../vendor/rapidocrlite/models");
    let engine = RapidOcrEngine::from_dir(&models_dir)
        .expect("vendored PP-OCRv6 models should initialize RapidOcrEngine");
    let blank = RgbaImage::from_pixel(128, 48, image::Rgba([255, 255, 255, 255]));
    let blocks = engine
        .recognize(&blank)
        .expect("recognize on blank image should succeed");
    assert!(blocks.is_empty());
}
