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
}


def main() -> int:
    root = pathlib.Path(__file__).resolve().parent.parent
    failures: list[str] = []
    seen: set[str] = set()

    for top in ("crates", "apps"):
        base = root / top
        if not base.exists():
            continue
        for path in sorted(base.rglob("*.rs")):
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
