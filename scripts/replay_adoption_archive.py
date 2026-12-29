#!/usr/bin/env python3
"""Run the Rust adoption regressions that require original operator-held records."""

from __future__ import annotations

import argparse
import os
from pathlib import Path
import re
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
ARCHIVE = "TAIRA_MIGRATION_INPUT_DIR"
MARKER = f'#[ignore = "requires the authenticated {ARCHIVE} archive"]'
IMPORT = ROOT / "crates/iroha_adoption_import/src"
BIN = IMPORT / "bin"
SUPPORT = BIN / "support/taira_genesis.rs"
SUITES = {
    "model": ("iroha_data_model", None),
    "core": ("iroha_core", None),
    "daemon": ("irohad_lib", None),
    "import": ("iroha_adoption_import", None),
    "history": ("iroha_adoption_import", "taira-verify-history"),
    "snapshot": ("iroha_adoption_import", "taira-verify-snapshot"),
    "boundary": ("iroha_adoption_import", "taira-observe-boundary"),
}


def sources(package: str, binary: str | None) -> list[Path]:
    """Match the library or binary and the test helpers included by that crate."""
    if binary:
        files = [BIN / f"{binary}.rs", *(BIN / binary).rglob("*.rs")]
        if binary != "taira-verify-history":
            files.append(SUPPORT)
        return files
    folder = "irohad" if package == "irohad_lib" else package
    root = ROOT / "crates" / folder / "src"
    return [p for p in root.rglob("*.rs") if not p.is_relative_to(root / "bin")]


def cases(files: list[Path]) -> list[str]:
    """Require a named test for every archive marker, with no duplicate filters."""
    names: list[str] = []
    for path in files:
        text = path.read_text(encoding="utf-8")
        for part in text.split(MARKER)[1:]:
            match = re.match(r"\s*(?:#\[test\]\s*)?fn (\w+)\(", part)
            if not match or match[1] in names:
                raise ValueError(f"ambiguous archive test in {path}")
            names.append(match[1])
    if not names:
        raise ValueError("no archive cases selected")
    return sorted(names)


def replay(suite: str, root: Path) -> None:
    """Run just the archive cases and require an explicit pass for every one."""
    package, binary = SUITES[suite]
    names = cases(sources(package, binary))
    command = ["cargo", "test", "--locked", "--offline", "-p", package]
    if package == "iroha_adoption_import":
        command += ["--features", "native-successor"]
    command += ["--bin", binary] if binary else ["--lib"]
    command += ["--", "--ignored", "--test-threads=2", *names]
    result = subprocess.run(
        command, cwd=ROOT, env={**os.environ, ARCHIVE: str(root)}, check=False,
        stdout=subprocess.PIPE, text=True,
    )
    print(result.stdout, end="", flush=True)
    result.check_returncode()
    passed = re.findall(r"^test (?:\w+::)*(\w+) \.\.\. ok$", result.stdout, re.MULTILINE)
    if sorted(passed) != names:
        raise ValueError(f"{suite} archive run did not match the selected cases")


def main() -> int:
    """Use an explicit, private input directory for the selected offline suites."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    parser.add_argument("--suite", action="append", choices=SUITES)
    args = parser.parse_args()
    root = args.archive.resolve(strict=True)
    if not root.is_dir() or root.is_relative_to(ROOT):
        parser.error("supply an archive directory outside the checkout")
    for name in args.suite or SUITES:
        replay(name, root)
    return 0


if __name__ == "__main__":
    sys.exit(main())
