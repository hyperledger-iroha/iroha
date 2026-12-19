#!/usr/bin/env python3
"""Check reviewed Rust items and root imports for the SORA Parliament and upgrade proofs."""

from __future__ import annotations

import argparse
import hashlib
import json
import sys
from pathlib import Path

from isi_catalog import CatalogError, rust_item, strip_comments
from sumeragi_contract import differences

LEAN = Path(__file__).resolve().parents[2] / "formal/lean"
LIBRARY = "ParliamentUpgrade"
MANIFEST = LEAN / "parliament_upgrade_anchors.json"


def reviewed_sources(lean: Path) -> dict[str, dict[str, str]]:
    """Collect Rust item digests for every module imported by the audited root."""
    sources = [lean / f"{LIBRARY}.lean", *(lean / LIBRARY).rglob("*.lean")]
    modules = {".".join(p.relative_to(lean).with_suffix("").parts): p for p in sources}
    todo = [LIBRARY]
    visited = set()
    result = {}
    while todo:
        module = todo.pop()
        if module in visited:
            continue
        if module not in modules:
            raise CatalogError(f"missing imported module {module}")
        visited.add(module)
        source = modules[module].read_text(encoding="utf-8")
        for line in strip_comments(source).splitlines():
            if line.startswith("import "):
                todo.extend(name for name in line.split()[1:] if name.startswith(f"{LIBRARY}."))
        anchors = {}
        for line in source.splitlines():
            if line.startswith("-- Rust: "):
                name = line.removeprefix("-- Rust: ").strip()
                if name in anchors:
                    raise CatalogError(f"{module}: duplicate Rust anchor {name}")
                _, _, item = rust_item(name)
                anchors[name] = hashlib.sha256(item.encode("utf-8")).hexdigest()
        if anchors:
            result[module] = anchors
        elif module != LIBRARY:
            raise CatalogError(f"{module}: no reviewed Rust items")
    if missing := modules.keys() - visited:
        raise CatalogError(f"root omits proof modules: {', '.join(sorted(missing))}")
    return result


def main() -> int:
    """Use --refresh only after comparing changed Rust with the model and its hypotheses."""
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--check", action="store_true", help="verify the reviewed source digests (default)")
    mode.add_argument("--refresh", action="store_true", help="record a completed source review")
    args = parser.parse_args()
    try:
        actual = reviewed_sources(LEAN)
        if args.refresh:
            MANIFEST.write_text(json.dumps(actual, indent=2, sort_keys=True) + "\n", encoding="utf-8")
        else:
            pinned = json.loads(MANIFEST.read_text(encoding="utf-8"))
            if not isinstance(pinned, dict):
                raise CatalogError("expected a source manifest keyed by Lean module")
            if changes := differences(actual, pinned):
                raise CatalogError("\n".join(changes))
    except (CatalogError, OSError, ValueError) as error:
        print(error, file=sys.stderr)
        return 1
    print(f"Checked {sum(map(len, actual.values()))} Rust item references in {len(actual)} proof modules.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
