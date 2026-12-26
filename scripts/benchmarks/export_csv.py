#!/usr/bin/env python3
"""Export benchmark JSON artefacts to CSV for automation dashboards."""

# Run with Python 3.11+ from the repository root. No environment settings are needed.
# The CLI reads local benchmark JSON and replaces only the corresponding CSV files
# for captures with at least one row.
from __future__ import annotations

import argparse
import csv
import json
from collections.abc import Callable, Sequence
from pathlib import Path


POSEIDON_PREFIX = "poseidon_microbench"
_METADATA_FIELDS = (
    "bundle",
    "capture_timestamp",
    "execution_mode",
    "gpu_backend",
    "host",
)
_LANE_FIELDS = (
    "mode",
    "mean_ms",
    "min_ms",
    "max_ms",
    "columns",
    "states",
    "iterations",
    "trace_log2",
    "warmups",
)
POSEIDON_COLUMNS = (*_METADATA_FIELDS, "labels", *_LANE_FIELDS, "speedup_vs_scalar")

MERKLE_COLUMNS = ("profile", "metal_available", "leaves", "cpu_ms", "metal_ms", "speedup")


def _poseidon_rows(data: dict, _profile: str) -> list[dict]:
    microbench = data.get("poseidon_microbench")
    if not isinstance(microbench, dict):
        return []

    metadata = {name: data.get(name) for name in _METADATA_FIELDS}
    labels = data.get("labels")
    metadata["labels"] = json.dumps(labels, sort_keys=True) if labels else ""
    rows = []
    for key in ("default", "scalar_lane"):
        lane = microbench.get(key)
        if isinstance(lane, dict):
            row = metadata | {name: lane.get(name) for name in _LANE_FIELDS}
            if key == "default":
                row["speedup_vs_scalar"] = microbench.get("speedup_vs_scalar")
            rows.append(row)
    return rows


def _merkle_rows(data: dict, profile: str) -> list[dict]:
    rows = data.get("rows")
    if not isinstance(rows, list):
        return []
    metadata = {"profile": profile, "metal_available": bool(data.get("metal_available"))}
    return [entry | metadata for entry in rows if isinstance(entry, dict)]


def _format_value(value: object) -> object:
    if value is None:
        return ""
    return str(value).lower() if isinstance(value, bool) else value


def _export_csv(
    directory: Path,
    pattern: str,
    columns: Sequence[str],
    build_rows: Callable[[dict, str], list[dict]],
) -> list[Path]:
    csv_paths = []
    for source in sorted(directory.glob(pattern)):
        with source.open(encoding="utf-8") as handle:
            rows = build_rows(json.load(handle), source.stem)
        if not rows:
            continue

        output = source.with_suffix(".csv")
        with output.open("w", encoding="utf-8", newline="") as handle:
            writer = csv.writer(handle)
            writer.writerow(columns)
            for row in rows:
                writer.writerow(_format_value(row.get(column)) for column in columns)
        csv_paths.append(output)
    return csv_paths


def export_poseidon_csv(directory: Path) -> list[Path]:
    """Convert Poseidon microbench JSON exports into CSV summaries."""
    return _export_csv(directory, f"{POSEIDON_PREFIX}*.json", POSEIDON_COLUMNS, _poseidon_rows)


def export_merkle_csv(directory: Path) -> list[Path]:
    """Convert Merkle threshold JSON exports into CSV summaries."""
    return _export_csv(directory, "*.json", MERKLE_COLUMNS, _merkle_rows)


def main(argv: Sequence[str] | None = None) -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--poseidon-dir",
        type=Path,
        default=Path("benchmarks/poseidon"),
        help="Directory that contains poseidon_microbench JSON exports.",
    )
    parser.add_argument(
        "--merkle-dir",
        type=Path,
        default=Path("benchmarks/merkle_threshold"),
        help="Directory that contains Merkle threshold JSON captures.",
    )
    args = parser.parse_args(argv)

    generated = export_poseidon_csv(args.poseidon_dir) + export_merkle_csv(args.merkle_dir)
    if generated:
        for path in generated:
            print(f"wrote {path}")
    else:
        print("no benchmark CSV outputs generated")


if __name__ == "__main__":
    main()
