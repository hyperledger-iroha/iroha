"""Guard the Rust library selection and the full-stream comparison."""

import json
from pathlib import Path
import sys
from unittest.mock import MagicMock

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts/formal"))
import fastpq_manifest_replay as replay


def test_build_artifacts():
    messages = [json.dumps({"reason": "build-finished"})]
    for lib in replay.CRATES:
        messages.append(json.dumps({"reason": "compiler-artifact", "target": {"name": lib},
                                    "filenames": [f"{lib}.rlib", f"{lib}.rmeta"]}))
    assert replay.libraries("\n".join(messages)) == {lib: Path(f"{lib}.rlib") for lib in replay.CRATES}
    with pytest.raises(ValueError, match="missing libraries"):
        replay.libraries("\n".join(messages[:-1]))
    messages.append(messages[-1].replace(".rlib", "-other.rlib"))
    with pytest.raises(ValueError, match="ambiguous library"):
        replay.libraries("\n".join(messages))


def test_complete_order_and_frames():
    lines = []
    for i in range(66):
        entry = "00" * (93 if i % 2 == 0 else 133)
        lines.extend([f"complete\t{i}\t{'00'*164}", f"entry\t{2*i}\t{entry}",
                      f"leaf\t{i}\t{entry}{'00'*166}", f"entry\t{2*i+1}\t{entry}"])
    raw = ("\n".join(lines) + "\n").encode()
    replay.compare(raw, raw)
    with pytest.raises(ValueError, match="TSV byte"):
        replay.compare(raw, raw[:-2] + b"1\n")
    with pytest.raises(ValueError, match="264 Rust rows"):
        replay.compare(b"", b"")
    for a, b in ((b"entry\t0", b"entry\t1"), (b"leaf\t0\t00", b"leaf\t0\t")):
        same = raw.replace(a, b, 1)
        with pytest.raises(ValueError, match="label or length"):
            replay.compare(same, same)


def test_busy_build_waits_and_keeps_the_complete_output(monkeypatch, capsys):
    process = MagicMock()
    process.__enter__.return_value = process
    process.returncode = 0
    process.communicate.side_effect = [
        replay.subprocess.TimeoutExpired("cargo", 1200), ("complete", None),
    ]
    monkeypatch.setattr(replay.subprocess, "Popen", lambda *args, **kwargs: process)
    assert replay.build_output(["cargo", "build"]) == "complete"
    assert "20 minutes" in capsys.readouterr().err
    process.kill.assert_not_called()
    process.terminate.assert_not_called()
    process.returncode = 1
    process.communicate.side_effect = [("error", None)]
    with pytest.raises(replay.subprocess.CalledProcessError, match="non-zero"):
        replay.build_output(["cargo", "build"])
