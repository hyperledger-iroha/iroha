"""Regression tests for the Swift status exporter and its CI wrapper."""

from __future__ import annotations

import os
import subprocess
import sys
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]


def test_telemetry_override_command(tmp_path: Path) -> None:
    exporter = [sys.executable, "scripts/swift_status_export.py"]
    args = ["list", "--store", str(tmp_path / "overrides.json"), "--json"]
    current = subprocess.run(
        [*exporter, "telemetry-override", *args],
        cwd=REPO_ROOT,
        text=True,
        capture_output=True,
    )
    assert current.returncode == 0, current.stderr
    assert current.stdout.strip() == "[]"
    retired = subprocess.run(
        [*exporter, "telemetry", "override", *args],
        cwd=REPO_ROOT,
        text=True,
        capture_output=True,
    )
    assert retired.returncode == 2
    assert "unrecognized arguments: telemetry override" in retired.stderr


def test_status_export_regenerates_export_checksum_labels(tmp_path: Path) -> None:
    export_dir = tmp_path / "exports"
    parity_export = export_dir / "renamed-parity-feed.json"
    ci_export = export_dir / "renamed-ci-feed.json"
    metadata_export = export_dir / "pipeline-metadata.json"
    sample_data = REPO_ROOT / "dashboards" / "data"
    metadata = tmp_path / "pipeline.json"
    metadata.write_text(
        (sample_data / "mobile_pipeline_metadata.sample.json")
        .read_text(encoding="utf-8")
        .replace("ci/xcode-swift-parity", "local-fixture"),
        encoding="utf-8",
    )
    absent = tmp_path / "absent"
    tmp_dir = tmp_path / "tmp"
    tmp_dir.mkdir()

    env = {
        key: value
        for key, value in os.environ.items()
        if not key.startswith("SWIFT_") and key != "MOBILE_PARITY_PIPELINE_METADATA"
    }
    env.update(
        {
            "TMPDIR": str(tmp_dir),
            "SWIFT_STATUS_DISABLE_HEALTH_OUTPUT": "1",
            "SWIFT_STATUS_DISABLE_METRICS": "1",
            "SWIFT_STATUS_EXPORT_OUT": str(tmp_path / "weekly_digest.md"),
            "SWIFT_STATUS_SUMMARY_OUT": str(tmp_path / "summary.json"),
            "SWIFT_PARITY_FEED_EXPORT_PATH": str(parity_export),
            "SWIFT_CI_FEED_EXPORT_PATH": str(ci_export),
            "SWIFT_PIPELINE_METADATA_FEED_PATH": str(metadata),
            "SWIFT_PIPELINE_METADATA_EXPORT_PATH": str(metadata_export),
            # Retired aliases must never select a sidecar or enable health output.
            "SWIFT_PARITY_FEED_CHECKSUM_PATH": str(absent),
            "SWIFT_CI_FEED_CHECKSUM_PATH": str(absent),
            "SWIFT_STATUS_HEALTHZ_PATH": str(tmp_path / "obsolete-health.json"),
        }
    )

    completed = subprocess.run(
        ["bash", "ci/swift_status_export.sh"],
        cwd=REPO_ROOT,
        env=env,
        text=True,
        capture_output=True,
        check=False,
    )
    assert completed.returncode == 0, completed.stdout + completed.stderr
    assert metadata_export.read_bytes() == metadata.read_bytes()
    assert not (tmp_path / "obsolete-health.json").exists()

    for exported in (parity_export, ci_export):
        sidecar = exported.with_name(exported.name + ".sha256")
        assert sidecar.is_file()
        checksum_fields = sidecar.read_text(encoding="utf-8").split()
        assert checksum_fields[-1] == exported.name

    checker = subprocess.run(
        [
            sys.executable,
            "scripts/check_swift_dashboard_data.py",
            "--require-checksum-sidecars",
            str(parity_export),
            str(ci_export),
        ],
        cwd=REPO_ROOT,
        text=True,
        capture_output=True,
        check=False,
    )
    assert checker.returncode == 0, checker.stdout + checker.stderr


def test_canonical_sidecar_paths_are_checked_before_export(tmp_path: Path) -> None:
    env = {
        key: value
        for key, value in os.environ.items()
        if not key.startswith("SWIFT_") and key != "MOBILE_PARITY_PIPELINE_METADATA"
    }
    for feed in ("PARITY", "CI"):
        missing = tmp_path / f"{feed}.sha256"
        completed = subprocess.run(
            ["bash", "ci/swift_status_export.sh"],
            cwd=REPO_ROOT,
            env={**env, f"SWIFT_{feed}_FEED_SHA256_PATH": str(missing)},
            text=True,
            capture_output=True,
            check=False,
        )
        assert completed.returncode != 0
        assert f"not found at {missing}" in completed.stderr
