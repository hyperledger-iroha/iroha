#!/usr/bin/env python3
"""Convert Android parity summaries into Prometheus textfile metrics.

Requires Python 3.11+ and a local summary JSON file. No environment variables
are needed. Only the specified Prometheus output path is written.
"""

from __future__ import annotations

import argparse
from datetime import datetime, timezone
from pathlib import Path
from typing import Iterable, List, Mapping, Optional

if __package__:
    from .telemetry.sdk_metrics import load_summary, metric_line, write_metrics
else:
    from telemetry.sdk_metrics import load_summary, metric_line, write_metrics


def _parse_iso8601(value: Optional[str]) -> Optional[datetime]:
    if not value:
        return None
    text = value.strip()
    if not text:
        return None
    if text.endswith("Z"):
        text = text[:-1] + "+00:00"
    try:
        return datetime.fromisoformat(text).astimezone(timezone.utc)
    except ValueError as exc:  # pragma: no cover - surfaced to CLI
        raise RuntimeError(f"invalid ISO-8601 timestamp: {value}") from exc


def _extract_pipeline_metrics(
    pipeline_block: Mapping[str, object],
    cluster: str,
) -> List[str]:
    metadata = pipeline_block.get("metadata")
    if not isinstance(metadata, dict):
        return []

    lines: List[str] = []
    job_name = metadata.get("job_name")
    job_duration = metadata.get("duration_seconds")
    if isinstance(job_name, str) and isinstance(job_duration, (int, float)):
        lines.append(
            metric_line(
                "android_parity_pipeline_job_duration_seconds",
                {"cluster": cluster, "job_name": job_name},
                float(job_duration),
            )
        )
    tests = metadata.get("tests")
    if not isinstance(tests, list):
        return lines
    for entry in tests:
        if not isinstance(entry, dict):
            continue
        test_name = entry.get("name")
        duration = entry.get("duration_seconds")
        if isinstance(test_name, str) and isinstance(duration, (int, float)):
            lines.append(
                metric_line(
                    "android_parity_pipeline_test_duration_seconds",
                    {"cluster": cluster, "test": test_name},
                    float(duration),
                )
            )
    return lines


def build_metrics(summary: Mapping[str, object], cluster: str) -> List[str]:
    labels = {"cluster": cluster}
    lines: List[str] = []

    generated_at = _parse_iso8601(summary.get("generated_at"))  # type: ignore[arg-type]
    if generated_at is not None:
        timestamp = int(generated_at.timestamp())
        lines.append(metric_line("android_parity_summary_timestamp_seconds", labels, timestamp))

    result = summary.get("result", {})
    error_count = 0.0
    result_status = "unknown"
    if isinstance(result, dict):
        raw_count = result.get("error_count", 0)
        try:
            error_count = float(raw_count)
        except (TypeError, ValueError):
            error_count = 0.0
        status_value = result.get("status")
        if isinstance(status_value, str) and status_value.strip():
            result_status = status_value.strip().lower()
    lines.append(metric_line("android_parity_error_count", labels, error_count))
    lines.append(
        metric_line(
            "android_parity_summary_status",
            {**labels, "status": result_status},
            1,
        )
    )

    state = summary.get("state")
    if isinstance(state, dict):
        regen_ts = _parse_iso8601(state.get("generated_at"))  # type: ignore[arg-type]
        if regen_ts is not None and generated_at is not None:
            age_hours = (generated_at - regen_ts).total_seconds() / 3600.0
            lines.append(metric_line("android_parity_regen_hours_since_success", labels, age_hours))
        owner = state.get("rotation_owner")
        if isinstance(owner, str) and owner:
            owner_labels = {"cluster": cluster, "rotation_owner": owner}
            cadence = state.get("cadence")
            if isinstance(cadence, str) and cadence:
                owner_labels["cadence"] = cadence
            lines.append(metric_line("android_parity_rotation_owner_info", owner_labels, 1))

    pipeline_block = summary.get("pipeline")
    if isinstance(pipeline_block, dict):
        lines.extend(_extract_pipeline_metrics(pipeline_block, cluster))

    return lines


def parse_args(argv: Optional[Iterable[str]] = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(description="Convert Android parity summary JSON into Prometheus metrics.")
    parser.add_argument("--summary", type=Path, required=True, help="Path to the parity summary JSON.")
    parser.add_argument("--output", type=Path, required=True, help="Destination path for Prometheus metrics.")
    parser.add_argument("--cluster", default="default", help="Cluster label for emitted metrics (default: default).")
    return parser.parse_args(list(argv) if argv is not None else None)


def main(argv: Optional[Iterable[str]] = None) -> int:
    args = parse_args(argv)
    summary = load_summary(args.summary)
    write_metrics(args.output, build_metrics(summary, args.cluster))
    return 0


if __name__ == "__main__":  # pragma: no cover - CLI entry
    raise SystemExit(main())
