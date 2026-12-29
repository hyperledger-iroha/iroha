#!/usr/bin/env python3
"""Verify the pinned telemetry metric catalog and its single typed consumer."""

from __future__ import annotations

import argparse
import collections
import hashlib
import re
from pathlib import Path

CATALOG = Path("crates/iroha_telemetry/src/metrics/catalog_v2.tsv")
SOURCE = Path("crates/iroha_telemetry/src/metrics.rs")
HEADER = "# iroha-telemetry-metric-catalog-v2"
BYTES = 118_466
SHA256 = "9d37954f39983c07ba4094788e1498421a7ce33c58dcab9b182a071a7caea846"
ROWS = 870
REGISTERED = 808
METHOD_COUNTS = {
    "float_counter_vec": 6,
    "float_gauge": 11,
    "float_gauge_vec": 34,
    "gauge": 276,
    "gauge_vec": 101,
    "histogram_vec": 2,
    "histogram_vec_with_buckets": 52,
    "histogram_with_buckets": 31,
    "int_counter": 90,
    "int_counter_vec": 232,
    "int_gauge": 12,
    "int_gauge_vec": 23,
}


def check(root: Path) -> list[str]:
    """Return deterministic findings for catalog or consumer drift."""
    findings: list[str] = []
    catalog_path = root / CATALOG
    source_path = root / SOURCE
    if not catalog_path.is_file():
        return [f"missing catalog: {CATALOG}"]
    if not source_path.is_file():
        return [f"missing source: {SOURCE}"]

    raw = catalog_path.read_bytes()
    if len(raw) != BYTES:
        findings.append(f"catalog bytes: expected {BYTES}, got {len(raw)}")
    digest = hashlib.sha256(raw).hexdigest()
    if digest != SHA256:
        findings.append(f"catalog sha256: expected {SHA256}, got {digest}")

    try:
        text = raw.decode("utf-8")
    except UnicodeDecodeError as error:
        findings.append(f"catalog is not UTF-8: {error}")
        return findings
    lines = text.splitlines()
    if not lines or lines[0] != HEADER:
        findings.append("catalog header changed")
        return findings

    keys: list[str] = []
    names: list[str] = []
    registered = 0
    for row, line in enumerate(lines[1:], 1):
        fields = line.split("\t")
        if len(fields) != 4:
            findings.append(f"catalog row {row} has {len(fields)} fields, expected 4")
            continue
        key, name, help_text, registration = fields
        if not key or not name or not help_text:
            findings.append(f"catalog row {row} has an empty required field")
        if registration == "registered":
            registered += 1
        elif registration != "unregistered":
            findings.append(f"catalog row {row} has invalid registration {registration!r}")
        keys.append(key)
        names.append(name)
    if len(keys) != ROWS:
        findings.append(f"catalog rows: expected {ROWS}, got {len(keys)}")
    if len(set(keys)) != len(keys):
        findings.append("catalog keys are not unique")
    if len(set(names)) != len(names):
        findings.append("catalog metric names are not unique")
    if registered != REGISTERED:
        findings.append(f"registered rows: expected {REGISTERED}, got {registered}")

    source = source_path.read_text(encoding="utf-8")
    consumer = 'include_str!("metrics/catalog_v2.tsv")'
    if source.count(consumer) != 1:
        findings.append(f"catalog consumer count: expected 1, got {source.count(consumer)}")
    if "catalog_v1.tsv" in source:
        findings.append("obsolete catalog_v1 consumer remains")

    start_marker = "let mut metrics = MetricFactory::new(&registry, &mut metric_specs);"
    end_marker = "metrics.finish();"
    if source.count(start_marker) != 1 or source.count(end_marker) != 1:
        findings.append("typed factory construction boundary changed")
        return findings
    construction = source.split(start_marker, 1)[1].split(end_marker, 1)[0]
    calls = re.findall(
        r"\bmetrics\s*\.\s*([a-z_]+)\s*\(\s*\"([^\"]+)\"",
        construction,
    )
    actual_keys = [key for _, key in calls]
    if actual_keys != keys:
        findings.append("typed factory key order differs from the pinned catalog")
    method_counts = dict(sorted(collections.Counter(method for method, _ in calls).items()))
    if method_counts != METHOD_COUNTS:
        findings.append(
            f"typed factory method inventory changed: expected {METHOD_COUNTS}, got {method_counts}"
        )
    if re.search(r"metric_specs\s*\.\s*(?:opts|histogram_opts)\s*\(", construction):
        findings.append("direct metric option construction bypasses the typed factory")
    if "register_guarded(&registry" in construction or "register!(" in construction:
        findings.append("duplicated metric registration remains in the construction pass")
    return findings


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parents[1])
    args = parser.parse_args()
    findings = check(args.root.resolve())
    if findings:
        for finding in findings:
            print(f"telemetry metric catalog guard: {finding}")
        return 1
    print(
        "telemetry metric catalog guard: "
        f"{ROWS} rows, {REGISTERED} registered, sha256={SHA256}"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
