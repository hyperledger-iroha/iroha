#!/usr/bin/env python3
"""Reject loop pricing and ranking changes at their corresponding Lean proofs.

After lake build Kotodama, run from formal/lean with
lake env python3 -B ../../scripts/formal/kotodama_loop_mutations.py.
"""

from pathlib import Path
import subprocess
import tempfile

import kotodama_flow_mutations as flow

MODEL = flow.LEAN / "Kotodama/LoopBudget.lean"
# Reuse the flow checker's exact edit and theorem-local Lean diagnostics.
MUTATIONS = (
    ("LostFinal", "Run.remaining", "s.iter * n + s.test.sum", "s.iter * n + 0"),
    ("FreeBody", "Run.remaining", "s.test.sum + s.body.sum", "s.test.sum + 0"),
    ("ResumeFault", "Slice.outcome", "bad : (measure t).ok = false", "bad : (measure t).ok = true"),
    ("StalledIndex", "counted_step", "fun i j => j = i + 1", "fun i j => j = i + 0"),
    ("StalledPage", "page_step", "j = (i + 1) %", "j = (i + 0) %"),
    ("ForgedPageCap", "Scan.selectedCap", "| none => 64", "| none => 1"),
    ("IgnoreRequest", "Scan.bounds", "selected ≠ request", "selected ≤ request"),
    ("OverScan", "Scan.bounds", "examined ≠ 64", "examined ≤ 64"),
    (
        "NetAsPeak",
        "page_returned",
        "(measure t).spend ≤ bound ∧ j = n",
        "(measure t).reserve ≤ bound ∧ j = n",
    ),
)


def check() -> None:
    """Require a passing baseline and a targeted proof failure for each isolated change."""
    original = MODEL.read_text(encoding="utf-8")
    cmd = ["lean", "-j1", "-DwarningAsError=true"]
    subprocess.run([*cmd, str(MODEL)], cwd=flow.LEAN, check=True)
    with tempfile.TemporaryDirectory(prefix="kotodama-loop-") as temp:
        for name, theorem, old, new in MUTATIONS:
            source = flow.mutate(original, old, new)
            path = Path(temp).resolve() / f"{name}.lean"
            path.write_text(source, encoding="utf-8")
            result = subprocess.run(
                [*cmd, "--json", str(path)], cwd=flow.LEAN, capture_output=True, text=True
            )
            if not flow.rejected(path, source, theorem, result):
                raise RuntimeError(
                    f"{name} did not fail the proof of {theorem} as expected "
                    f"(exit {result.returncode})\n{result.stdout}\n{result.stderr}"
                )
            print(f"{name} rejected by {theorem}", flush=True)


if __name__ == "__main__":
    check()
