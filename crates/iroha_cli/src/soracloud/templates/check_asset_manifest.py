#!/usr/bin/env python3
"""Validate the versioned Soracloud template preimages and Rust consumers."""

from __future__ import annotations

import hashlib
import json
import re
from pathlib import Path

HERE = Path(__file__).resolve().parent
MANIFEST = HERE / "asset_manifest.json"
SOURCE = HERE.parents[1] / "soracloud.rs"
MARKER_RE = re.compile(r"__SORACLOUD_TEMPLATE_[A-Z0-9_]+?__")


def main() -> int:
    manifest = json.loads(MANIFEST.read_text(encoding="utf-8"))
    if manifest.get("schema") != "iroha_cli.soracloud.template-assets.v1":
        raise SystemExit("unexpected Soracloud template manifest schema")

    records = manifest.get("assets")
    if not isinstance(records, list) or manifest.get("asset_count") != len(records):
        raise SystemExit("Soracloud template asset_count does not match records")

    source = SOURCE.read_text(encoding="utf-8")
    seen: set[str] = set()
    for expected_order, record in enumerate(records):
        if record.get("order") != expected_order:
            raise SystemExit(f"non-canonical asset order at row {expected_order}")
        relative = record.get("path")
        if not isinstance(relative, str) or relative in seen:
            raise SystemExit(f"invalid or duplicate asset path: {relative!r}")
        seen.add(relative)

        path = HERE / relative
        data = path.read_bytes()
        digest = hashlib.sha256(data).hexdigest()
        if len(data) != record.get("bytes"):
            raise SystemExit(f"byte length mismatch for {relative}")
        if digest != record.get("sha256"):
            raise SystemExit(f"SHA-256 mismatch for {relative}")

        text = data.decode("utf-8")
        markers = list(dict.fromkeys(MARKER_RE.findall(text)))
        if markers != record.get("markers"):
            raise SystemExit(f"marker inventory mismatch for {relative}")

        include = f'include_str!("soracloud/templates/{relative}")'
        consumers = source.count(include)
        if consumers != record.get("consumer_count"):
            raise SystemExit(
                f"consumer count mismatch for {relative}: "
                f"expected {record.get('consumer_count')}, found {consumers}"
            )

    disk_assets = sorted(
        path.name
        for path in HERE.iterdir()
        if path.is_file()
        and path.name not in {"asset_manifest.json", "check_asset_manifest.py"}
    )
    if disk_assets != sorted(seen):
        raise SystemExit("manifest does not cover every top-level template asset")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
