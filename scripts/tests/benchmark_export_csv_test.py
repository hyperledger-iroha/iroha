"""Check local benchmark CSV exports with Python 3.11+ and pytest in temporary directories."""

import csv
import json
from pathlib import Path

import pytest

from scripts.benchmarks import export_csv


def test_microbench_preserves_columns_labels_and_row_order(tmp_path: Path) -> None:
    source = tmp_path / "poseidon_microbench_run.json"
    data = {
        "bundle": "a,b",
        "host": "demo",
        "labels": {"z": True, "a": "x"},
        "poseidon_microbench": {
            "scalar_lane": {"mode": "scalar", "speedup_vs_scalar": 7},
            "default": {"mode": "auto", "mean_ms": 1.5, "host": "ignored"},
            "speedup_vs_scalar": 2,
        },
    }
    source.write_text(json.dumps(data), encoding="utf-8")
    (tmp_path / "manifest.json").write_text("ignored", encoding="utf-8")
    output = source.with_suffix(".csv")
    assert export_csv.export_poseidon_csv(tmp_path) == [output]
    with output.open(encoding="utf-8", newline="") as stream:
        rows = list(csv.reader(stream))
    assert rows[0] == (
        "bundle capture_timestamp execution_mode gpu_backend host labels mode mean_ms min_ms "
        "max_ms columns states iterations trace_log2 warmups speedup_vs_scalar"
    ).split()
    shared = ["a,b", "", "", "", "demo", '{"a": "x", "z": true}']
    assert rows[1:] == [
        shared + ["auto", "1.5"] + [""] * 7 + ["2"],
        shared + ["scalar"] + [""] * 9,
    ]


def test_merkle_uses_capture_metadata_and_sorted_outputs(tmp_path: Path) -> None:
    row = {"profile": "ignored", "metal_available": False, "leaves": 0, "extra": 42}
    data = {"metal_available": True, "rows": [None, row, {"cpu_ms": False}]}
    for name in ("z", "a"):
        (tmp_path / f"{name}.json").write_text(json.dumps(data), encoding="utf-8")
    assert export_csv.export_merkle_csv(tmp_path) == [tmp_path / "a.csv", tmp_path / "z.csv"]
    assert (tmp_path / "a.csv").read_bytes() == (
        b"profile,metal_available,leaves,cpu_ms,metal_ms,speedup\r\n"
        b"a,true,0,,,\r\na,true,,false,,\r\n"
    )


def test_cli_empty_captures_leave_existing_csv_untouched(
    tmp_path: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    source = tmp_path / "poseidon_microbench_empty.json"
    source.write_text('{"poseidon_microbench":{"default":null},"rows":[1]}', encoding="utf-8")
    output = source.with_suffix(".csv")
    output.write_bytes(b"previous")
    export_csv.main(["--merkle-dir", str(tmp_path), "--poseidon-dir", str(tmp_path)])
    assert capsys.readouterr().out == "no benchmark CSV outputs generated\n"
    assert output.read_bytes() == b"previous"
    assert export_csv.export_merkle_csv(tmp_path / "absent") == []
