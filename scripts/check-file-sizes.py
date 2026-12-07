#!/usr/bin/env python3
"""Enforce Rust source file line-count caps so new monoliths cannot sneak in.

Any new `.rs` file under `crates/` must stay at or below `DEFAULT_MAX_LINES`.
Existing legacy large files carry an explicit ratchet cap equal to their
current size: they may only shrink over time, never grow.
"""

from __future__ import annotations

import pathlib
import sys

DEFAULT_MAX_LINES = 800

# Ratchet caps for existing large files. Lower these as files are split further.
LEGACY_CAPS: dict[str, int] = {
    "crates/app/src/controller.rs": 4554,
    "crates/app/src/watermark_editor.rs": 4491,
    "crates/app/src/overlay/mod.rs": 3318,
    "crates/app/src/image_editor.rs": 2892,
    "crates/app/src/session.rs": 2739,
    "crates/app/src/settings_view.rs": 2731,
    "crates/capture/src/watermark.rs": 2301,
    "crates/scroll/src/stitch/mod.rs": 2275,
    "crates/scroll/src/lib.rs": 2196,
    "crates/scroll/src/stitch/tests.rs": 2062,
    "crates/recorder/src/pointer.rs": 1963,
    "crates/app/src/annotate/mod.rs": 1786,
    "crates/app/src/updater/mod.rs": 1708,
    "crates/app/src/annotate/tests.rs": 1631,
    "crates/store/src/history.rs": 1455,
    "crates/app/src/scroll_bar.rs": 1343,
    "crates/recorder/src/lib.rs": 1292,
    "crates/recorder/src/video/macos.rs": 1161,
    "crates/capture/src/lib.rs": 1092,
    "crates/app/src/pin.rs": 1031,
    "crates/store/src/config/tests.rs": 1007,
    "crates/store/src/config/mod.rs": 914,
    "crates/recorder/src/tests.rs": 897,
    "crates/app/src/annotate/raster.rs": 866,
    "crates/recorder/src/video/mp4_colour.rs": 853,
    "crates/scroll/src/stitch/matcher.rs": 828,
    "crates/app/src/annotate/paint.rs": 802,
}


def main() -> int:
    root = pathlib.Path(__file__).resolve().parent.parent
    crates = root / "crates"
    failures: list[str] = []
    seen: set[str] = set()

    for path in sorted(crates.rglob("*.rs")):
        rel = path.relative_to(root).as_posix()
        seen.add(rel)
        line_count = sum(1 for _ in path.open("rb"))
        cap = LEGACY_CAPS.get(rel, DEFAULT_MAX_LINES)
        if line_count > cap:
            failures.append(
                f"{rel}: {line_count} lines exceeds cap {cap} "
                f"(split into smaller submodules instead of growing monoliths)"
            )

    stale = sorted(set(LEGACY_CAPS) - seen)
    for rel in stale:
        failures.append(f"stale LEGACY_CAPS entry (remove it): {rel}")

    if failures:
        for msg in failures:
            print(f"::error::{msg}", file=sys.stderr)
        return 1

    print(
        f"file-size guardrail OK: checked {len(seen)} Rust files "
        f"(default cap {DEFAULT_MAX_LINES}, {len(LEGACY_CAPS)} legacy ratchets)"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
