#!/usr/bin/env python3
"""Emit Prometheus metrics for the Swift sample smoke summary.

Requires Python 3.11+ and a local summary JSON file. No environment variables
are needed. Only the specified Prometheus output path is written.
"""

from __future__ import annotations

import argparse
from pathlib import Path
from typing import Iterable, List, Mapping, MutableMapping, Optional

if __package__:
    from .telemetry.sdk_metrics import load_summary, metric_line, write_metrics
else:
    from telemetry.sdk_metrics import load_summary, metric_line, write_metrics


def _extract_samples(
    summary: Mapping[str, object],
    base_labels: Mapping[str, str],
) -> List[str]:
    samples_block = summary.get("samples")
    if not isinstance(samples_block, list):
        return []

    lines: List[str] = []
    for entry in samples_block:
        if not isinstance(entry, MutableMapping):
            continue
        sample_name = str(entry.get("sample", "unknown"))
        status = str(entry.get("status", "unknown")).lower()
        duration_raw = entry.get("duration_seconds", 0)
        try:
            duration_value = float(duration_raw)
        except (TypeError, ValueError):
            duration_value = 0.0
        reason = str(entry.get("reason", "") or "")

        sample_labels = {**base_labels, "sample": sample_name}
        status_labels = {**sample_labels, "status": status or "unknown"}
        lines.append(metric_line("swift_samples_sample_status", status_labels, 1))
        lines.append(
            metric_line("swift_samples_sample_duration_seconds", sample_labels, duration_value)
        )
        if reason:
            reason_labels = {**status_labels, "reason": reason}
            lines.append(metric_line("swift_samples_sample_reason_info", reason_labels, 1))

    return lines


def build_metrics(summary: Mapping[str, object], cluster: str) -> List[str]:
    base_labels = {"cluster": cluster}
    lines: List[str] = []

    destination = str(summary.get("destination", "") or "unknown")
    overall = str(summary.get("overall_status", "") or "unknown").lower()

    info_labels = {**base_labels, "destination": destination, "status": overall}
    lines.append(metric_line("swift_samples_report_info", info_labels, 1))

    derived_base = str(summary.get("derived_data_base", "") or "")
    if derived_base:
        lines.append(
            metric_line(
                "swift_samples_derived_data_path_info",
                {**base_labels, "path": derived_base},
                1,
            )
        )

    lines.extend(_extract_samples(summary, base_labels))
    return lines


def parse_args(argv: Optional[Iterable[str]] = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Convert Swift sample smoke summaries into Prometheus metrics."
    )
    parser.add_argument(
        "--summary",
        type=Path,
        required=True,
        help="Path to scripts/check_swift_samples.sh summary JSON.",
    )
    parser.add_argument(
        "--output",
        type=Path,
        required=True,
        help="Destination Prometheus textfile path.",
    )
    parser.add_argument(
        "--cluster",
        default="default",
        help="Cluster label to include in metrics (default: default).",
    )
    return parser.parse_args(list(argv) if argv is not None else None)


def main(argv: Optional[Iterable[str]] = None) -> int:
    args = parse_args(argv)
    summary = load_summary(args.summary)
    write_metrics(args.output, build_metrics(summary, args.cluster))
    return 0


if __name__ == "__main__":  # pragma: no cover - CLI entry
    raise SystemExit(main())
