"""Generator failures must never validate or overwrite a reference file."""

import os
import subprocess
from pathlib import Path

import pytest

SCRIPT = Path(__file__).with_name("consistency.sh")


@pytest.mark.parametrize("generator", ["exit 0", "printf partial; exit 1"])
@pytest.mark.parametrize("update", [False, True])
def test_failed_or_empty_schema_is_rejected(tmp_path, generator, update):
    schema = tmp_path / "docs/source/references/schema.json"
    schema.parent.mkdir(parents=True)
    original = "preserve this" if update else ""
    schema.write_text(original, encoding="utf-8")
    kagami = tmp_path / "fake kagami"
    kagami.write_text(f"#!/bin/sh\n{generator}\n", encoding="utf-8")
    kagami.chmod(0o755)
    args = ["--update"] if update else []
    result = subprocess.run(
        [SCRIPT, *args, "schema"],
        cwd=tmp_path,
        env={**os.environ, "BIN_KAGAMI": str(kagami)},
        capture_output=True,
        text=True,
        check=False,
    )
    assert result.returncode != 0
    assert "Failed to generate docs/source/references/schema.json" in result.stderr
    assert schema.read_text(encoding="utf-8") == original
