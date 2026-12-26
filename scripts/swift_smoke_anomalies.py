#!/usr/bin/env python3
"""Build a redacted anomaly summary for the XCFramework smoke harness.

Uses only the Python 3.11+ standard library. No environment settings are needed.
Reads a local result JSON and optional log paths, writing only the requested output.
"""

from __future__ import annotations

import argparse
import json
from datetime import datetime, timezone
from pathlib import Path
from typing import Sequence


def _iso_now() -> str:
    return datetime.now(timezone.utc).replace(microsecond=0).isoformat().replace("+00:00", "Z")


def _relative_logs(logs_root: Path, lane: str) -> list[str]:
    lane_root = logs_root / lane
    candidates = (lane_root / "build.log", lane_root / "test.log")
    return [str(path.relative_to(logs_root)) for path in candidates if path.exists()]


def summarize_anomalies(result_path: Path, logs_root: Path | None = None) -> dict:
    data = json.loads(result_path.read_text(encoding="utf-8"))
    anomalies = []
    for lane in data.get("buildkite", {}).get("lanes", []):
        name = str(lane.get("name", ""))
        if not name:
            continue
        status = lane.get("status")
        if status is None:
            status = "pass" if float(lane.get("success_rate_14_runs", 0.0)) >= 1.0 else "fail"
        if status == "pass":
            continue

        entry = {"lane": name, "status": status}
        if message := lane.get("notes"):
            entry["message"] = message
        if logs_root:
            logs = _relative_logs(logs_root, name.rsplit(":", 1)[-1])
            if logs:
                entry["logs"] = logs
        anomalies.append(entry)

    return {
        "generated_at": _iso_now(),
        "open_incidents": data.get("alert_state", {}).get("open_incidents", []),
        "lanes": anomalies,
    }


def _build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(description="Create XCFramework smoke anomaly summary.")
    parser.add_argument("--result", required=True, type=Path, help="Path to smoke harness JSON output.")
    parser.add_argument("--logs-root", type=Path, help="Root directory containing per-lane logs.")
    parser.add_argument("--out", required=True, type=Path, help="Output anomaly JSON path.")
    return parser


def main(argv: Sequence[str] | None = None) -> int:
    parser = _build_parser()
    args = parser.parse_args(argv)
    payload = summarize_anomalies(args.result, args.logs_root)
    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(json.dumps(payload, indent=2) + "\n", encoding="utf-8")
    print(f"[xcframework] anomaly summary written to {args.out}")
    return 0


if __name__ == "__main__":  # pragma: no cover - CLI entry point
    raise SystemExit(main())
