#!/usr/bin/env python3
"""Verify and package vendored RapidOCRLite PP-OCRv6 models for GitHub Releases.

The models live in `vendor/rapidocrlite/models/` alongside `manifest.json` so
they stay version-controlled with the repository while remaining excluded from
the macOS .app / Windows setup.exe installers.

Usage:
  scripts/package-rapidocr-models.py --verify-only
  scripts/package-rapidocr-models.py --out dist
"""

import argparse
import hashlib
import json
import pathlib
import sys
import zipfile

ROOT = pathlib.Path(__file__).resolve().parent.parent
MODELS_DIR = ROOT / "vendor" / "rapidocrlite" / "models"
MANIFEST_PATH = MODELS_DIR / "manifest.json"
FIXED_ZIP_TIME = (2026, 1, 1, 0, 0, 0)


def sha256_file(path: pathlib.Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1 << 20), b""):
            digest.update(chunk)
    return digest.hexdigest()


def load_and_verify() -> dict:
    if not MANIFEST_PATH.is_file():
        raise SystemExit(f"missing RapidOCRLite model manifest: {MANIFEST_PATH}")

    manifest = json.loads(MANIFEST_PATH.read_text(encoding="utf-8"))
    files = manifest.get("files")
    if not isinstance(files, dict) or not files:
        raise SystemExit(f"invalid or empty files map in {MANIFEST_PATH}")

    for name, spec in files.items():
        path = MODELS_DIR / name
        if not path.is_file():
            raise SystemExit(f"missing model file referenced in manifest: {path}")
        actual_size = path.stat().st_size
        expected_size = spec.get("size")
        if actual_size != expected_size:
            raise SystemExit(
                f"size mismatch for {name}: actual {actual_size}, manifest {expected_size}"
            )
        actual_sha = sha256_file(path)
        expected_sha = spec.get("sha256", "")
        if actual_sha.lower() != expected_sha.lower():
            raise SystemExit(
                f"sha256 mismatch for {name}: actual {actual_sha}, manifest {expected_sha}"
            )

    return manifest


def write_archive(manifest: dict, out_dir: pathlib.Path) -> pathlib.Path:
    archive_name = manifest.get("archive_name")
    if not archive_name or "/" in archive_name or "\\" in archive_name:
        raise SystemExit(f"invalid archive_name in manifest: {archive_name!r}")

    out_dir.mkdir(parents=True, exist_ok=True)
    archive_path = out_dir / archive_name
    tmp_path = out_dir / f".{archive_name}.tmp"

    members = sorted(manifest["files"].keys()) + ["manifest.json"]
    with zipfile.ZipFile(tmp_path, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=6) as zf:
        for name in members:
            src = MODELS_DIR / name
            info = zipfile.ZipInfo(filename=name, date_time=FIXED_ZIP_TIME)
            info.compress_type = zipfile.ZIP_DEFLATED
            info.external_attr = 0o644 << 16
            zf.writestr(info, src.read_bytes())

    tmp_path.replace(archive_path)
    return archive_path


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--verify-only", action="store_true")
    parser.add_argument("--out", type=pathlib.Path)
    args = parser.parse_args()

    manifest = load_and_verify()
    print(
        f"rapidocr models OK: {manifest['id']} v{manifest['version']} "
        f"({len(manifest['files'])} files)"
    )

    if args.verify_only:
        return 0
    if not args.out:
        parser.error("either --verify-only or --out DIR is required")

    archive = write_archive(manifest, args.out)
    print(f"packaged {archive} ({archive.stat().st_size} bytes, sha256 {sha256_file(archive)})")
    return 0


if __name__ == "__main__":
    sys.exit(main())
