"""Regression coverage for the local Android and Swift Prometheus exporters."""

import json
from pathlib import Path

import pytest

from scripts import android_parity_metrics as android
from scripts import swift_samples_metrics as swift


def test_android_metrics_keep_pipeline_order_and_skip_incomplete_entries() -> None:
    metadata = {
        "job_name": 'build "A"',
        "duration_seconds": 3,
        "tests": [None, {"name": "missing"}, {"name": "test\nA", "duration_seconds": 1.5}],
    }
    summary = {
        "generated_at": "1970-01-01T00:00:00Z",
        "result": {"status": " OK ", "error_count": "0"},
        "pipeline": {"metadata": metadata},
    }
    assert android.build_metrics(summary, "lab") == [
        'android_parity_summary_timestamp_seconds{cluster="lab"} 0',
        'android_parity_error_count{cluster="lab"} 0.0',
        'android_parity_summary_status{cluster="lab",status="ok"} 1',
        r'android_parity_pipeline_job_duration_seconds{cluster="lab",job_name="build \"A\""} 3.0',
        r'android_parity_pipeline_test_duration_seconds{cluster="lab",test="test\nA"} 1.5',
    ]


def test_swift_labels_and_durations_in_textfile(tmp_path: Path) -> None:
    source = tmp_path / "sample.json"
    output = tmp_path / "metrics" / "swift.prom"
    sample = {"sample": "demo", "status": "", "reason": 'x\\y\n"z"', "duration_seconds": "?"}
    source.write_text(json.dumps({"samples": [None, sample]}), encoding="utf-8")

    assert swift.main(["--summary", str(source), "--output", str(output)]) == 0
    assert output.read_bytes() == (
        'swift_samples_report_info{cluster="default",destination="unknown",status="unknown"} 1\n'
        'swift_samples_sample_status{cluster="default",sample="demo",status="unknown"} 1\n'
        'swift_samples_sample_duration_seconds{cluster="default",sample="demo"} 0.0\n'
        'swift_samples_sample_reason_info{cluster="default",sample="demo",status="unknown",'
        r'reason="x\\y\n\"z\""} 1' "\n"
    ).encode()


@pytest.mark.parametrize("exporter", [android, swift])
def test_summary_errors_leave_the_output_untouched(tmp_path: Path, exporter) -> None:
    source = tmp_path / "summary.json"
    output = tmp_path / "existing.prom"
    output.write_text("previous\n", encoding="utf-8")
    args = ["--summary", str(source), "--output", str(output)]
    with pytest.raises(RuntimeError, match="summary JSON not found"):
        exporter.main(args)
    source.write_text("{", encoding="utf-8")
    with pytest.raises(RuntimeError, match="invalid JSON in"):
        exporter.main(args)
    assert output.read_bytes() == b"previous\n"
