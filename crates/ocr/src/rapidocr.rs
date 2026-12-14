//! Native RapidOCRLite (PP-OCRv6) OCR backend loaded dynamically at runtime.
//!
//! Uses OS-native dynamic library loading (`dlopen` / `LoadLibraryW`) so the
//! crate requires no extra Cargo dependencies and degrades cleanly on targets
//! without a bundled `rapidocrlite` library (e.g. Windows ARM64).

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{Context as _, Result, bail};

use crate::{OcrEngine, RgbaImage, TextBlock, TextBounds};

const RPOCR_OK: c_int = 0;
const RPOCR_MODEL_PPOCR: c_int = 1;

#[repr(C)]
struct RpocrOcr {
    _private: [u8; 0],
}

/// Binary-compatible mirror of `rpocr_options` in `vendor/rapidocrlite/include/rapidocrlite.h`.
#[repr(C)]
#[derive(Clone, Copy)]
struct RpocrOptions {
    struct_size: c_int,
    backend: c_int,
    det_threshold: f32,
    det_box_threshold: f32,
    det_unclip_ratio: f32,
    det_limit_side_len: c_int,
    rec_height: c_int,
    rec_max_width: c_int,
    rec_batch_size: c_int,
    rec_batch_width_bucket: c_int,
    rec_parallelism: c_int,
    hybrid_graph_parallelism: c_int,
    det_batch_size: c_int,
    batch_preprocess_parallelism: c_int,
    image_batch_parallelism: c_int,
    det_limit_type: c_int,
    det_mean: [f32; 3],
    det_std: [f32; 3],
    rec_mean: [f32; 3],
    rec_std: [f32; 3],
    det_use_dilation: c_int,
    det_max_candidates: c_int,
    vulkan_device_index: c_int,
    rec_fast_mode: c_int,
    model_type: c_int,
    use_cls: c_int,
    cls_thresh: f32,
    cls_batch_size: c_int,
    cls_height: c_int,
    cls_width: c_int,
    cls_crop_long_lines: c_int,
    cls_model: *const c_char,
}

#[repr(C)]
struct RpocrImage {
    width: c_int,
    height: c_int,
    rgb: *const u8,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct RpocrPoint {
    x: f32,
    y: f32,
}

#[repr(C)]
struct RpocrTextBox {
    text: *mut c_char,
    confidence: f32,
    bbox_x: c_int,
    bbox_y: c_int,
    bbox_w: c_int,
    bbox_h: c_int,
    box_points: [RpocrPoint; 4],
}

#[repr(C)]
struct RpocrResult {
    items: *mut RpocrTextBox,
    count: usize,
}

type OptionsInitExFn = unsafe extern "C" fn(*mut RpocrOptions, usize);
type CreateFn = unsafe extern "C" fn(
    *const c_char,
    *const c_char,
    *const c_char,
    *const RpocrOptions,
) -> *mut RpocrOcr;
type DestroyFn = unsafe extern "C" fn(*mut RpocrOcr);
type RecognizeFn =
    unsafe extern "C" fn(*mut RpocrOcr, *const RpocrImage, *mut RpocrResult) -> c_int;
type ResultFreeFn = unsafe extern "C" fn(*mut RpocrResult);
type LastErrorFn = unsafe extern "C" fn() -> *const c_char;

/// Resolved PP-OCRv6 model files for RapidOCRLite.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RapidOcrModels {
    pub det: PathBuf,
    pub rec: PathBuf,
    pub dict: PathBuf,
    pub cls: Option<PathBuf>,
}

impl RapidOcrModels {
    /// Discover `det` / `rec` ONNX models and dictionary file inside `dir`.
    ///
    /// Accepts canonical short names (`det.onnx`, `rec.onnx`, `dict.txt`,
    /// optional `cls.onnx`) as well as standard RapidOCR filenames such as
    /// `ch_PP-OCRv6_det_infer.onnx` / `ppocrv6_dict.txt`.
    pub fn discover(dir: impl AsRef<Path>) -> Result<Self> {
        let dir = dir.as_ref();
        match crate::rapidocr_model_status(dir) {
            crate::RapidOcrModelStatus::Incompatible {
                installed_version,
                min_compatible_version,
                ..
            } => {
                bail!(
                    "RapidOCR models version {installed_version} is incompatible (requires >= {min_compatible_version}); please re-download in Settings -> Text Recognition"
                );
            }
            crate::RapidOcrModelStatus::Corrupted { reason, .. } => {
                bail!(
                    "RapidOCR models in {} are corrupted ({reason}); please re-download in Settings -> Text Recognition",
                    dir.display()
                );
            }
            _ => {}
        }
        Self::discover_unchecked(dir)
    }

    pub(crate) fn discover_unchecked(dir: &Path) -> Result<Self> {
        if !dir.is_dir() {
            bail!(
                "RapidOCR models directory not found: {} (expected PP-OCRv6 det.onnx, rec.onnx, dict.txt)",
                dir.display()
            );
        }

        let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
            .with_context(|| format!("failed to read RapidOCR models directory {}", dir.display()))?
            .filter_map(|entry| entry.ok().map(|e| e.path()))
            .filter(|path| path.is_file())
            .collect();
        entries.sort();

        let det = pick_file(&entries, "det.onnx", "onnx", &["det"]).ok_or_else(|| {
            anyhow::anyhow!(
                "RapidOCR detector model (*.onnx with 'det') not found in {}",
                dir.display()
            )
        })?;
        let rec = pick_file(&entries, "rec.onnx", "onnx", &["rec"]).ok_or_else(|| {
            anyhow::anyhow!(
                "RapidOCR recognizer model (*.onnx with 'rec') not found in {}",
                dir.display()
            )
        })?;
        let dict =
            pick_file(&entries, "dict.txt", "txt", &["dict", "keys"]).ok_or_else(|| {
                anyhow::anyhow!(
                    "RapidOCR dictionary file (*.txt with 'dict' or 'keys') not found in {}",
                    dir.display()
                )
            })?;
        let cls = pick_file(&entries, "cls.onnx", "onnx", &["cls", "ori"]);

        Ok(Self {
            det,
            rec,
            dict,
            cls,
        })
    }
}

fn pick_file(
    entries: &[PathBuf],
    exact_name: &str,
    extension: &str,
    keywords: &[&str],
) -> Option<PathBuf> {
    if let Some(exact) = entries.iter().find(|path| {
        path.file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.eq_ignore_ascii_case(exact_name))
    }) {
        return Some(exact.clone());
    }

    let mut candidates: Vec<&PathBuf> = entries
        .iter()
        .filter(|path| {
            let ext_ok = path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case(extension));
            if !ext_ok {
                return false;
            }
            let stem = path
                .file_stem()
                .and_then(|s| s.to_str())
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_default();
            keywords.iter().any(|kw| stem.contains(kw))
        })
        .collect();

    // Prefer v6 over v5 over other versions when multiple models coexist.
    candidates.sort_by_key(|path| {
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        let rank = if name.contains("v6") {
            0
        } else if name.contains("v5") {
            1
        } else {
            2
        };
        (rank, name)
    });

    candidates.first().map(|path| (*path).clone())
}

/// Where the RapidOCRLite backend looks for PP-OCRv6 models:
/// `$SNAPIT_RAPIDOCR_MODELS`, then `models/rapidocr/` next to the executable,
/// then `~/.snapit/models/rapidocr`.
pub fn rapidocr_models_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("SNAPIT_RAPIDOCR_MODELS") {
        return PathBuf::from(dir);
    }
    let beside_exe = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join("models").join("rapidocr")));
    if let Some(dir) = beside_exe.filter(|dir| dir.is_dir()) {
        return dir;
    }
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"));
    home.map(PathBuf::from)
        .unwrap_or_default()
        .join(".snapit")
        .join("models")
        .join("rapidocr")
}

/// Platform filename for the RapidOCRLite shared library.
fn library_filename() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        "librapidocrlite.dylib"
    }
    #[cfg(windows)]
    {
        "rapidocrlite.dll"
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        "librapidocrlite.so"
    }
}

/// Rust target triple matching `vendor/rapidocrlite/<triple>/`.
fn vendor_target_dir() -> Option<&'static str> {
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        Some("aarch64-apple-darwin")
    }
    #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
    {
        Some("x86_64-apple-darwin")
    }
    #[cfg(all(windows, target_arch = "x86_64"))]
    {
        Some("x86_64-pc-windows-msvc")
    }
    #[cfg(not(any(
        all(target_os = "macos", target_arch = "aarch64"),
        all(target_os = "macos", target_arch = "x86_64"),
        all(windows, target_arch = "x86_64")
    )))]
    {
        None
    }
}

/// Candidate paths searched when dynamically loading `rapidocrlite`.
pub fn library_candidates() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    let filename = library_filename();

    if let Some(explicit) = std::env::var_os("SNAPIT_RAPIDOCR_LIB")
        && !explicit.is_empty()
    {
        paths.push(PathBuf::from(explicit));
    }

    if let Ok(exe) = std::env::current_exe()
        && let Some(exe_dir) = exe.parent()
    {
        paths.push(exe_dir.join(filename));
        #[cfg(target_os = "macos")]
        {
            // Inside SnapIt.app/Contents/MacOS/SnapIt -> ../Frameworks/librapidocrlite.dylib
            paths.push(exe_dir.join("../Frameworks").join(filename));
        }
    }

    if let Some(triple) = vendor_target_dir() {
        let manifest_vendor = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../vendor/rapidocrlite")
            .join(triple)
            .join(filename);
        paths.push(manifest_vendor);

        if let Ok(cwd) = std::env::current_dir() {
            paths.push(cwd.join("vendor/rapidocrlite").join(triple).join(filename));
        }
    }

    paths.push(PathBuf::from(filename));
    paths
}

struct RapidOcrLib {
    module: *mut c_void,
    options_init_ex: OptionsInitExFn,
    create: CreateFn,
    destroy: DestroyFn,
    recognize: RecognizeFn,
    result_free: ResultFreeFn,
    last_error: LastErrorFn,
}

// SAFETY: Dynamic library handles and resolved C function pointers are immutable
// after loading and safe to share across threads.
unsafe impl Send for RapidOcrLib {}
unsafe impl Sync for RapidOcrLib {}

impl Drop for RapidOcrLib {
    fn drop(&mut self) {
        if !self.module.is_null() {
            unsafe {
                platform_dl::close(self.module);
            }
            self.module = std::ptr::null_mut();
        }
    }
}

impl RapidOcrLib {
    fn load_default() -> Result<Self> {
        let mut errors = Vec::new();
        for candidate in library_candidates() {
            let is_bare_name = candidate.parent().is_none_or(|p| p.as_os_str().is_empty());
            if !is_bare_name && !candidate.is_file() {
                continue;
            }
            match Self::load_from(&candidate) {
                Ok(lib) => return Ok(lib),
                Err(err) => errors.push(format!("{}: {err:#}", candidate.display())),
            }
        }
        if errors.is_empty() {
            bail!(
                "RapidOCRLite library ({}) not found; place it beside the app or set SNAPIT_RAPIDOCR_LIB",
                library_filename()
            );
        }
        bail!(
            "failed to load RapidOCRLite library ({}): {}",
            library_filename(),
            errors.join("; ")
        )
    }

    fn load_from(path: &Path) -> Result<Self> {
        let module = unsafe { platform_dl::open(path)? };
        let result = (|| -> Result<Self> {
            let options_init_ex: OptionsInitExFn =
                unsafe { load_symbol(module, b"rpocr_options_init_ex\0")? };
            let create: CreateFn = unsafe { load_symbol(module, b"rpocr_create\0")? };
            let destroy: DestroyFn = unsafe { load_symbol(module, b"rpocr_destroy\0")? };
            let recognize: RecognizeFn = unsafe { load_symbol(module, b"rpocr_recognize\0")? };
            let result_free: ResultFreeFn =
                unsafe { load_symbol(module, b"rpocr_result_free\0")? };
            let last_error: LastErrorFn = unsafe { load_symbol(module, b"rpocr_last_error\0")? };
            Ok(Self {
                module,
                options_init_ex,
                create,
                destroy,
                recognize,
                result_free,
                last_error,
            })
        })();
        if result.is_err() {
            unsafe {
                platform_dl::close(module);
            }
        }
        result
    }

    fn last_error_message(&self) -> String {
        let ptr = unsafe { (self.last_error)() };
        if ptr.is_null() {
            return "unknown RapidOCRLite error".to_string();
        }
        unsafe { CStr::from_ptr(ptr) }
            .to_string_lossy()
            .into_owned()
    }
}

unsafe fn load_symbol<T: Copy>(module: *mut c_void, name_nul: &[u8]) -> Result<T> {
    debug_assert_eq!(std::mem::size_of::<T>(), std::mem::size_of::<*mut c_void>());
    let ptr = unsafe { platform_dl::symbol(module, name_nul)? };
    Ok(unsafe { std::mem::transmute_copy::<*mut c_void, T>(&ptr) })
}

#[cfg(unix)]
mod platform_dl {
    use std::ffi::{CStr, CString, c_char, c_int, c_void};
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    use anyhow::{Result, bail};

    const RTLD_NOW: c_int = 2;

    unsafe extern "C" {
        fn dlopen(filename: *const c_char, flag: c_int) -> *mut c_void;
        fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
        fn dlclose(handle: *mut c_void) -> c_int;
        fn dlerror() -> *const c_char;
    }

    pub unsafe fn open(path: &Path) -> Result<*mut c_void> {
        let c_path = CString::new(path.as_os_str().as_bytes())?;
        let handle = unsafe { dlopen(c_path.as_ptr(), RTLD_NOW) };
        if handle.is_null() {
            bail!("dlopen failed: {}", last_dlerror());
        }
        Ok(handle)
    }

    pub unsafe fn symbol(handle: *mut c_void, name_nul: &[u8]) -> Result<*mut c_void> {
        let ptr = unsafe { dlsym(handle, name_nul.as_ptr().cast()) };
        if ptr.is_null() {
            let name = CStr::from_bytes_with_nul(name_nul)
                .map(|s| s.to_string_lossy())
                .unwrap_or_default();
            bail!("missing symbol {name}: {}", last_dlerror());
        }
        Ok(ptr)
    }

    pub unsafe fn close(handle: *mut c_void) {
        let _ = unsafe { dlclose(handle) };
    }

    fn last_dlerror() -> String {
        let err = unsafe { dlerror() };
        if err.is_null() {
            "unknown dlopen error".to_string()
        } else {
            unsafe { CStr::from_ptr(err) }
                .to_string_lossy()
                .into_owned()
        }
    }
}

#[cfg(windows)]
mod platform_dl {
    use std::ffi::{CStr, c_char, c_void};
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    use anyhow::{Result, bail};

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LoadLibraryW(lp_lib_file_name: *const u16) -> *mut c_void;
        fn GetProcAddress(h_module: *mut c_void, lp_proc_name: *const c_char) -> *mut c_void;
        fn FreeLibrary(h_lib_module: *mut c_void) -> i32;
        fn GetLastError() -> u32;
    }

    pub unsafe fn open(path: &Path) -> Result<*mut c_void> {
        let wide: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let handle = unsafe { LoadLibraryW(wide.as_ptr()) };
        if handle.is_null() {
            let code = unsafe { GetLastError() };
            bail!("LoadLibraryW failed (Win32 error {code})");
        }
        Ok(handle)
    }

    pub unsafe fn symbol(handle: *mut c_void, name_nul: &[u8]) -> Result<*mut c_void> {
        let ptr = unsafe { GetProcAddress(handle, name_nul.as_ptr().cast()) };
        if ptr.is_null() {
            let code = unsafe { GetLastError() };
            let name = CStr::from_bytes_with_nul(name_nul)
                .map(|s| s.to_string_lossy())
                .unwrap_or_default();
            bail!("missing symbol {name} (Win32 error {code})");
        }
        Ok(ptr)
    }

    pub unsafe fn close(handle: *mut c_void) {
        let _ = unsafe { FreeLibrary(handle) };
    }
}

struct SendHandle(*mut RpocrOcr);

// SAFETY: RapidOCRLite's opaque `rpocr_ocr*` handle is wrapped in a `Mutex` so
// only one thread invokes `rpocr_recognize` / `rpocr_destroy` at a time.
unsafe impl Send for SendHandle {}

/// RapidOCRLite PP-OCRv6 engine backed by the dynamically loaded native library.
pub struct RapidOcrEngine {
    handle: Mutex<SendHandle>,
    lib: RapidOcrLib,
}

impl Drop for RapidOcrEngine {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.handle.lock()
            && !guard.0.is_null()
        {
            unsafe {
                (self.lib.destroy)(guard.0);
            }
            guard.0 = std::ptr::null_mut();
        }
    }
}

impl RapidOcrEngine {
    /// Load RapidOCRLite using the default models directory ([`rapidocr_models_dir`]).
    pub fn from_default_dir() -> Result<Self> {
        Self::from_dir(rapidocr_models_dir())
    }

    /// Load RapidOCRLite using PP-OCRv6 models discovered inside `models_dir`.
    pub fn from_dir(models_dir: impl AsRef<Path>) -> Result<Self> {
        let models = RapidOcrModels::discover(models_dir)?;
        Self::from_models(&models)
    }

    /// Load RapidOCRLite with explicit model paths.
    pub fn from_models(models: &RapidOcrModels) -> Result<Self> {
        let lib = RapidOcrLib::load_default()?;
        Self::from_lib_and_models(lib, models)
    }

    fn from_lib_and_models(lib: RapidOcrLib, models: &RapidOcrModels) -> Result<Self> {
        let det = path_to_cstring(&models.det)?;
        let rec = path_to_cstring(&models.rec)?;
        let dict = path_to_cstring(&models.dict)?;
        let cls = models.cls.as_deref().map(path_to_cstring).transpose()?;

        let mut options = unsafe { std::mem::zeroed::<RpocrOptions>() };
        unsafe {
            (lib.options_init_ex)(&mut options, std::mem::size_of::<RpocrOptions>());
        }
        options.model_type = RPOCR_MODEL_PPOCR;
        if let Some(ref cls_path) = cls {
            options.use_cls = 1;
            options.cls_model = cls_path.as_ptr();
        } else {
            options.use_cls = 0;
            options.cls_model = std::ptr::null();
        }

        let handle = unsafe { (lib.create)(det.as_ptr(), rec.as_ptr(), dict.as_ptr(), &options) };
        if handle.is_null() {
            bail!("rpocr_create failed: {}", lib.last_error_message());
        }

        Ok(Self {
            handle: Mutex::new(SendHandle(handle)),
            lib,
        })
    }
}

fn path_to_cstring(path: &Path) -> Result<CString> {
    let text = path
        .to_str()
        .with_context(|| format!("non-UTF-8 model path: {}", path.display()))?;
    CString::new(text).with_context(|| format!("model path contains NUL byte: {}", path.display()))
}

fn rgba_to_rgb(image: &RgbaImage) -> Vec<u8> {
    let raw = image.as_raw();
    let mut rgb = Vec::with_capacity((raw.len() / 4) * 3);
    for px in raw.as_chunks::<4>().0 {
        rgb.push(px[0]);
        rgb.push(px[1]);
        rgb.push(px[2]);
    }
    rgb
}

impl OcrEngine for RapidOcrEngine {
    fn name(&self) -> &'static str {
        "RapidOCRLite"
    }

    fn recognize(&self, image: &RgbaImage) -> Result<Vec<TextBlock>> {
        let width = i32::try_from(image.width()).context("image width exceeds i32")?;
        let height = i32::try_from(image.height()).context("image height exceeds i32")?;
        if width <= 0 || height <= 0 {
            return Ok(Vec::new());
        }

        let rgb = rgba_to_rgb(image);
        let input = RpocrImage {
            width,
            height,
            rgb: rgb.as_ptr(),
        };
        let mut result = RpocrResult {
            items: std::ptr::null_mut(),
            count: 0,
        };

        let guard = self
            .handle
            .lock()
            .map_err(|_| anyhow::anyhow!("RapidOCRLite handle mutex poisoned"))?;
        let status = unsafe { (self.lib.recognize)(guard.0, &input, &mut result) };
        if status != RPOCR_OK {
            let err = self.lib.last_error_message();
            unsafe {
                (self.lib.result_free)(&mut result);
            }
            bail!("rpocr_recognize failed (code {status}): {err}");
        }

        let mut blocks = Vec::with_capacity(result.count);
        if !result.items.is_null() && result.count > 0 {
            let items = unsafe { std::slice::from_raw_parts(result.items, result.count) };
            for item in items {
                if item.text.is_null() {
                    continue;
                }
                let text = unsafe { CStr::from_ptr(item.text) }
                    .to_string_lossy()
                    .into_owned();
                if text.trim().is_empty() {
                    continue;
                }
                let bounds = TextBounds::new(
                    item.bbox_x as f32,
                    item.bbox_y as f32,
                    item.bbox_w.max(0) as f32,
                    item.bbox_h.max(0) as f32,
                );
                let mut block = TextBlock::new(text, bounds);
                if item.confidence.is_finite() {
                    block = block.with_confidence(item.confidence);
                }
                blocks.push(block);
            }
        }

        unsafe {
            (self.lib.result_free)(&mut result);
        }

        Ok(blocks)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgba_to_rgb_drops_alpha_in_row_major_order() {
        let img = RgbaImage::from_raw(2, 1, vec![10, 20, 30, 255, 40, 50, 60, 128]).unwrap();
        assert_eq!(rgba_to_rgb(&img), vec![10, 20, 30, 40, 50, 60]);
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
}
