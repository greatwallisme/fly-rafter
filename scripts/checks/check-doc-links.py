#!/usr/bin/env python3
"""Check Markdown documentation for dangling local `doc/...` references.

Scans repository Markdown outside `.planning/` (historical planning logs are
point-in-time records) and fails when a referenced local `doc/...` file or
directory does not exist. External dougong/dsh paths under `doc/maintenance/`
and `doc/research/` are not repository paths and are skipped. The `.ci/` tree
is CI-only reference checkouts of other repositories (deepseek-harness,
dougong); their Markdown references resolve against their own repo roots and
are not this repository's documentation.

Usage:
    python3 scripts/checks/check-doc-links.py
"""

from __future__ import annotations

import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SKIP_DIRS = {".git", "target", "node_modules", ".planning", ".ci"}
EXTERNAL_PREFIXES = ("doc/maintenance/", "doc/research/")
REF = re.compile(r"doc/[A-Za-z0-9_./-]+")


def markdown_files() -> list[Path]:
    files: list[Path] = []
    for path in sorted(ROOT.rglob("*.md")):
        rel = path.relative_to(ROOT)
        if any(part in SKIP_DIRS for part in rel.parts):
            continue
        files.append(path)
    return files


def main() -> int:
    missing: list[tuple[str, int, str]] = []
    for path in markdown_files():
        text = path.read_text(encoding="utf-8")
        for lineno, line in enumerate(text.splitlines(), 1):
            for match in REF.finditer(line):
                raw = match.group(0).rstrip(".,;:)`]}\"'")
                if not raw.startswith("doc/"):
                    continue
                if raw.startswith(EXTERNAL_PREFIXES):
                    continue
                # Strip #anchor and trailing punctuation beyond the path.
                target = raw.split("#", 1)[0].rstrip(".,;:)`]}\"'")
                if target.endswith("/"):
                    exists = (ROOT / target).is_dir()
                elif "." in Path(target).name:
                    exists = (ROOT / target).is_file()
                else:
                    # Bare prose token such as `doc/review` is not a link.
                    continue
                if not exists:
                    missing.append((path.relative_to(ROOT).as_posix(), lineno, target))

    if missing:
        sys.stderr.write("dangling doc references:\n")
        for rel, lineno, target in missing:
            sys.stderr.write(f"  {rel}:{lineno}: {target}\n")
        return 1
    print(f"doc links ok ({len(markdown_files())} markdown files)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
