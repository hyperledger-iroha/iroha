"""Mutation tests for the exact PR prebuilt-binary manifest."""

from __future__ import annotations

import json
import subprocess
import sys
from pathlib import Path

import pytest


ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts/check_prebuilt_binary_artifact.py"
COMMIT = "a" * 40


def fixture(tmp_path: Path) -> tuple[Path, Path]:
    artifact = tmp_path / "bins"
    artifact.mkdir()
    for index, name in enumerate(("iroha", "iroha3d", "kagami", "koto"), 1):
        (artifact / name).write_bytes(f"binary-{index}\0payload".encode())
    qualification = tmp_path / "qualification.json"
    qualification.write_text(
        json.dumps(
            {
                "qualification": "qualified",
                "review": {
                    "artifact_id": "314159",
                    "reviewed_by": "release-reviewer",
                },
            },
            sort_keys=True,
        )
        + "\n",
        encoding="utf-8",
    )
    return artifact, qualification


def run(operation: str, artifact: Path, qualification: Path) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [
            sys.executable,
            str(SCRIPT),
            operation,
            "--root",
            str(artifact),
            "--source-commit",
            COMMIT,
            "--qualification",
            str(qualification),
        ],
        check=False,
        capture_output=True,
        text=True,
    )


def test_create_and_verify_exact_artifact(tmp_path: Path) -> None:
    artifact, qualification = fixture(tmp_path)
    assert run("create", artifact, qualification).returncode == 0
    assert run("verify", artifact, qualification).returncode == 0
    value = json.loads((artifact / "prebuilt_binary_manifest.v1.json").read_text())
    assert [row["path"] for row in value["files"]] == [
        "iroha",
        "iroha3d",
        "kagami",
        "koto",
    ]
    assert value["source_commit"] == COMMIT
    assert value["qualification"]["artifact_id"] == "314159"


@pytest.mark.parametrize("mutation", ("payload", "qualification", "source", "extra"))
def test_mutations_fail_closed(tmp_path: Path, mutation: str) -> None:
    artifact, qualification = fixture(tmp_path)
    assert run("create", artifact, qualification).returncode == 0
    source = COMMIT
    if mutation == "payload":
        (artifact / "iroha3d").write_bytes(b"replaced")
    elif mutation == "qualification":
        qualification.write_text(
            '{"qualification":"qualified","review":{"artifact_id":"271828",'
            '"reviewed_by":"release-reviewer"}}\n',
            encoding="utf-8",
        )
    elif mutation == "source":
        source = "b" * 40
    else:
        (artifact / "unexpected").write_bytes(b"extra")
    result = subprocess.run(
        [
            sys.executable,
            str(SCRIPT),
            "verify",
            "--root",
            str(artifact),
            "--source-commit",
            source,
            "--qualification",
            str(qualification),
        ],
        check=False,
        capture_output=True,
        text=True,
    )
    assert result.returncode == 2


def test_pending_qualification_cannot_create_manifest(tmp_path: Path) -> None:
    artifact, qualification = fixture(tmp_path)
    qualification.write_text(
        '{"qualification":"pending","review":{"artifact_id":null,'
        '"reviewed_by":null}}\n',
        encoding="utf-8",
    )
    assert run("create", artifact, qualification).returncode == 2
    assert not (artifact / "prebuilt_binary_manifest.v1.json").exists()
