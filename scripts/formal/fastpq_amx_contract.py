#!/usr/bin/env python3
"""Check the Rust sources reviewed for the FASTPQ and AMX Lean models.

Requires Python 3.11+ and a checkout. Paths are relative to this script.
The default --check is read-only. Use --refresh after reviewing changed Rust
against its named model and hypotheses. Build and kernel-check both Lake targets
separately. Each root imports every proof and example in its library.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import sys
from pathlib import Path

from isi_catalog import CatalogError, rust_item
from sumeragi_contract import differences

LEAN = Path(__file__).resolve().parents[2] / "formal/lean"
MANIFEST = LEAN / "fastpq_amx_anchors.json"
LIBRARIES = ("Fastpq", "Amx")
ANCHOR_PREFIX = "-- Rust: "


def reviewed_sources() -> dict[str, dict[str, str]]:
    """Find module-local Rust declarations and verify that the kernel audit imports each module."""
    result = {}
    for library in LIBRARIES:
        paths = {library: LEAN / f"{library}.lean"}
        for path in (LEAN / library).rglob("*.lean"):
            paths[".".join(path.relative_to(LEAN).with_suffix("").parts)] = path
        todo = [library]
        seen = set()
        while todo:
            module = todo.pop()
            if module in seen:
                continue
            if module not in paths:
                raise CatalogError(f"missing imported module {module}")
            seen.add(module)
            pins = {}
            for line in paths[module].read_text(encoding="utf-8").splitlines():
                if line.startswith(f"import {library}."):
                    todo.append(line.split()[1])
                if line.startswith(ANCHOR_PREFIX):
                    anchor = line.removeprefix(ANCHOR_PREFIX).strip()
                    if anchor in pins:
                        raise CatalogError(f"{module}: duplicate Rust anchor {anchor}")
                    _, _, source = rust_item(anchor)
                    pins[anchor] = hashlib.sha256(source.encode("utf-8")).hexdigest()
            if pins:
                result[module] = pins
            elif module not in (library, f"{library}.Examples"):
                raise CatalogError(f"{module}: missing Rust anchors")
        if seen != paths.keys():
            raise CatalogError(f"{library}: unimported modules: {', '.join(sorted(paths.keys() - seen))}")
    return result


def main() -> int:
    """Check the pinned digests or explicitly record a completed source review."""
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--check", action="store_true", help="check source digests (default)")
    mode.add_argument("--refresh", action="store_true", help="record reviewed source digests")
    args = parser.parse_args()
    try:
        actual = reviewed_sources()
        if args.refresh:
            MANIFEST.write_text(json.dumps(actual, indent=2, sort_keys=True) + "\n", encoding="utf-8")
            return 0
        pinned = json.loads(MANIFEST.read_text(encoding="utf-8"))
        if not isinstance(pinned, dict):
            raise ValueError("expected a table of reviewed models")
        problems = differences(actual, pinned)
        if problems:
            raise CatalogError("\n".join(problems))
    except (CatalogError, OSError, ValueError) as error:
        print(error, file=sys.stderr)
        return 1
    print(f"Rust source anchors match for {len(actual)} FASTPQ and AMX Lean modules.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
