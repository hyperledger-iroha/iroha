"""Check that nightly Sumeragi seed evidence cannot pass with incomplete coverage."""

from pathlib import Path
import subprocess
import sys

import pytest


ROOT = Path(__file__).resolve().parents[2]
CHECK = ROOT / "scripts/sumeragi_simulator_receipt.py"
LABELS = ["exact-quorum" if i == 37 else f"F{i}" for i in range(1, 40)] + ["F9r", "F21+O3", "F32s"]


@pytest.mark.parametrize(
    "fault",
    [None, "short", "failed", "duplicate", "missing", "unfinished", "substitute",
     "filtered", "extra-ignored", "ambiguous"],
)
def test_nightly_seed_receipt(tmp_path, fault):
    lines = [f"{label}: 10000 seeds passed, 0 failed" for label in LABELS]
    if fault == "short":
        lines[-1] = "F32s: 1 seeds passed, 0 failed"
    if fault == "failed":
        lines[8] = "F9: 9999 seeds passed, 1 failed"
    if fault == "duplicate":
        lines.append(lines[0])
    if fault == "missing":
        lines.remove("F38: 10000 seeds passed, 0 failed")
    if fault == "substitute":
        lines[36] = "F37: 10000 seeds passed, 0 failed"
    lines.append("F35 regressions: 4 seeds passed, 0 failed; heights 9")
    if fault != "unfinished":
        passed = 1 if fault == "filtered" else 49
        ignored = 3 if fault == "extra-ignored" else 2
        lines.append(
            f"test result: ok. {passed} passed; 0 failed; {ignored} ignored; 0 measured; 41 filtered out"
        )
    if fault == "ambiguous":
        lines.append(lines[-1])
    log = tmp_path / "simulator.log"
    log.write_text("\n".join(lines) + "\n")
    run = subprocess.run([sys.executable, str(CHECK), str(log)], capture_output=True, text=True)
    if fault:
        assert run.returncode == 1 and "incomplete" in run.stderr
    else:
        assert run.returncode == 0, run.stderr
        assert "420000" in run.stdout
        workflow = (ROOT / ".github/workflows/nightly_sumeragi.yml").read_text()
        assert "python3 scripts/sumeragi_simulator_receipt.py" in workflow
        assert "sim::tests::f22_idle_chain_100k_intervals" in workflow
