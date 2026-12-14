//! Version manifest and integrity verification for RapidOCRLite PP-OCRv6 models.

use std::collections::BTreeMap;
use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use crate::RapidOcrModels;

const EXPECTED_MANIFEST_JSON: &str =
    include_str!("../../../vendor/rapidocrlite/models/manifest.json");

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RapidOcrFileSpec {
    pub size: u64,
    pub sha256: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RapidOcrManifest {
    pub id: String,
    pub version: String,
    pub min_compatible_version: String,
    pub archive_name: String,
    pub files: BTreeMap<String, RapidOcrFileSpec>,
}

impl RapidOcrManifest {
    pub fn total_bytes(&self) -> u64 {
        self.files.values().map(|spec| spec.size).sum()
    }
}

/// The model manifest bundled with this version of SnapIt.
pub fn expected_rapidocr_manifest() -> &'static RapidOcrManifest {
    static MANIFEST: OnceLock<RapidOcrManifest> = OnceLock::new();
    MANIFEST.get_or_init(|| {
        serde_json::from_str(EXPECTED_MANIFEST_JSON)
            .expect("bundled vendor/rapidocrlite/models/manifest.json must be valid JSON")
    })
}

/// Verification status of the local RapidOCRLite models directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RapidOcrModelStatus {
    /// Installed manifest matches this app's expected version and all files match expected sizes.
    Ready { version: String, dir: PathBuf },
    /// Installed model is older than expected but still >= `min_compatible_version`.
    UpdateAvailable {
        installed_version: String,
        latest_version: String,
        dir: PathBuf,
    },
    /// Installed model is older than `min_compatible_version` (or wrong model ID) and must be updated.
    Incompatible {
        installed_version: String,
        min_compatible_version: String,
        latest_version: String,
        dir: PathBuf,
    },
    /// Manifest exists (or is unreadable) and expected files are missing or have wrong sizes.
    Corrupted { reason: String, dir: PathBuf },
    /// No `manifest.json`, but user manually placed valid `det` / `rec` / `dict` files.
    Custom { dir: PathBuf },
    /// No models installed yet.
    Missing { dir: PathBuf },
}

/// Inspect `dir` against the expected RapidOCRLite manifest (fast metadata check for UI/startup).
pub fn rapidocr_model_status(dir: impl AsRef<Path>) -> RapidOcrModelStatus {
    rapidocr_model_status_against(dir.as_ref(), expected_rapidocr_manifest())
}

pub(crate) fn rapidocr_model_status_against(
    dir: &Path,
    expected: &RapidOcrManifest,
) -> RapidOcrModelStatus {
    let manifest_path = dir.join("manifest.json");
    if !manifest_path.is_file() {
        return if RapidOcrModels::discover_unchecked(dir).is_ok() {
            RapidOcrModelStatus::Custom {
                dir: dir.to_path_buf(),
            }
        } else {
            RapidOcrModelStatus::Missing {
                dir: dir.to_path_buf(),
            }
        };
    }

    let installed: RapidOcrManifest = match fs::read_to_string(&manifest_path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
    {
        Some(manifest) => manifest,
        None => {
            return RapidOcrModelStatus::Corrupted {
                reason: "unreadable manifest.json".to_string(),
                dir: dir.to_path_buf(),
            };
        }
    };

    if installed.id != expected.id {
        return RapidOcrModelStatus::Incompatible {
            installed_version: installed.version,
            min_compatible_version: expected.min_compatible_version.clone(),
            latest_version: expected.version.clone(),
            dir: dir.to_path_buf(),
        };
    }

    // Verify all files listed by the installed manifest exist and match expected sizes.
    for (name, spec) in &installed.files {
        let path = dir.join(name);
        match fs::metadata(&path) {
            Ok(meta) if meta.is_file() && meta.len() == spec.size => {}
            Ok(meta) => {
                return RapidOcrModelStatus::Corrupted {
                    reason: format!("{name} size {} != expected {}", meta.len(), spec.size),
                    dir: dir.to_path_buf(),
                };
            }
            Err(_) => {
                return RapidOcrModelStatus::Corrupted {
                    reason: format!("missing {name}"),
                    dir: dir.to_path_buf(),
                };
            }
        }
    }

    if !version_is_at_least(&installed.version, &expected.min_compatible_version) {
        return RapidOcrModelStatus::Incompatible {
            installed_version: installed.version,
            min_compatible_version: expected.min_compatible_version.clone(),
            latest_version: expected.version.clone(),
            dir: dir.to_path_buf(),
        };
    }

    if installed.version != expected.version
        || installed.files != expected.files
    {
        return RapidOcrModelStatus::UpdateAvailable {
            installed_version: installed.version,
            latest_version: expected.version.clone(),
            dir: dir.to_path_buf(),
        };
    }

    RapidOcrModelStatus::Ready {
        version: installed.version,
        dir: dir.to_path_buf(),
    }
}

/// Full SHA-256 and size verification of every file in `dir` against `manifest`.
pub fn verify_rapidocr_dir_sha256(dir: &Path, manifest: &RapidOcrManifest) -> Result<()> {
    for (name, spec) in &manifest.files {
        let path = dir.join(name);
        let mut file = fs::File::open(&path)
            .with_context(|| format!("missing extracted model file {}", path.display()))?;
        let actual_size = file.metadata()?.len();
        if actual_size != spec.size {
            bail!(
                "model file {name} size mismatch: got {actual_size}, expected {}",
                spec.size
            );
        }
        let mut hasher = Sha256::new();
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let n = file.read(&mut buf)?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
        }
        let actual_sha: String = hasher
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        if !actual_sha.eq_ignore_ascii_case(&spec.sha256) {
            bail!(
                "model file {name} SHA-256 mismatch: got {actual_sha}, expected {}",
                spec.sha256
            );
        }
    }
    Ok(())
}

/// Numeric dot-separated version comparison (`"2026.12" >= "2026.2"`).
pub fn version_is_at_least(installed: &str, required: &str) -> bool {
    let parse = |s: &str| -> Vec<u64> {
        s.trim()
            .trim_start_matches('v')
            .split('.')
            .map(|part| part.parse::<u64>().unwrap_or(0))
            .collect()
    };
    let a = parse(installed);
    let b = parse(required);
    let len = a.len().max(b.len());
    for i in 0..len {
        let av = *a.get(i).unwrap_or(&0);
        let bv = *b.get(i).unwrap_or(&0);
        if av != bv {
            return av > bv;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_manifest(version: &str, min_compat: &str) -> RapidOcrManifest {
        let mut files = BTreeMap::new();
        files.insert(
            "det.onnx".into(),
            RapidOcrFileSpec {
                size: 3,
                sha256: "2c26b46b68ffc68ff99b453c1d30413413422d706483bfa0f98a5e886266e7ae".into(),
            },
        );
        files.insert(
            "rec.onnx".into(),
            RapidOcrFileSpec {
                size: 3,
                sha256: "fcde2b2edba56bf408601fb721fe9b5c338d10ee429ea04fae5511b68fbf8fb9".into(),
            },
        );
        files.insert(
            "dict.txt".into(),
            RapidOcrFileSpec {
                size: 3,
                sha256: "baa5a0964d3320fbc0c6a922140453c8513ea24ab8fd0577034804a967248096".into(),
            },
        );
        RapidOcrManifest {
            id: "ppocrv6-small".into(),
            version: version.into(),
            min_compatible_version: min_compat.into(),
            archive_name: "SnapIt-rapidocr-ppocrv6-small.zip".into(),
            files,
        }
    }

    #[test]
    fn version_comparison_handles_numeric_segments() {
        assert!(version_is_at_least("2026.12", "2026.12"));
        assert!(version_is_at_least("2026.12", "2026.2"));
        assert!(version_is_at_least("2027.1", "2026.12"));
        assert!(!version_is_at_least("2026.11", "2026.12"));
    }

    #[test]
    fn status_detects_ready_update_incompatible_corrupted_and_custom() {
        let dir = std::env::temp_dir().join(format!(
            "snapit-rapidocr-status-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let expected = sample_manifest("2026.12", "2026.10");
        assert!(matches!(
            rapidocr_model_status_against(&dir, &expected),
            RapidOcrModelStatus::Missing { .. }
        ));

        fs::write(dir.join("det.onnx"), b"foo").unwrap();
        fs::write(dir.join("rec.onnx"), b"bar").unwrap();
        fs::write(dir.join("dict.txt"), b"baz").unwrap();
        assert!(matches!(
            rapidocr_model_status_against(&dir, &expected),
            RapidOcrModelStatus::Custom { .. }
        ));

        // Ready
        fs::write(
            dir.join("manifest.json"),
            serde_json::to_string(&expected).unwrap(),
        )
        .unwrap();
        assert!(matches!(
            rapidocr_model_status_against(&dir, &expected),
            RapidOcrModelStatus::Ready { .. }
        ));
        verify_rapidocr_dir_sha256(&dir, &expected).unwrap();

        // UpdateAvailable (compatible older version)
        let older_compat = sample_manifest("2026.11", "2026.10");
        fs::write(
            dir.join("manifest.json"),
            serde_json::to_string(&older_compat).unwrap(),
        )
        .unwrap();
        assert!(matches!(
            rapidocr_model_status_against(&dir, &expected),
            RapidOcrModelStatus::UpdateAvailable { .. }
        ));

        // Incompatible (older than min_compatible_version)
        let too_old = sample_manifest("2026.9", "2026.9");
        fs::write(
            dir.join("manifest.json"),
            serde_json::to_string(&too_old).unwrap(),
        )
        .unwrap();
        assert!(matches!(
            rapidocr_model_status_against(&dir, &expected),
            RapidOcrModelStatus::Incompatible { .. }
        ));

        // Corrupted (size mismatch)
        fs::write(
            dir.join("manifest.json"),
            serde_json::to_string(&expected).unwrap(),
        )
        .unwrap();
        fs::write(dir.join("det.onnx"), b"corrupted").unwrap();
        assert!(matches!(
            rapidocr_model_status_against(&dir, &expected),
            RapidOcrModelStatus::Corrupted { .. }
        ));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn vendored_models_pass_full_sha256_verification() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../vendor/rapidocrlite/models");
        let manifest = expected_rapidocr_manifest();
        assert!(matches!(
            rapidocr_model_status(&dir),
            RapidOcrModelStatus::Ready { .. }
        ));
        verify_rapidocr_dir_sha256(&dir, manifest).unwrap();
    }
}
