#!/usr/bin/env python3
"""Require each gas model mutation to break a specific Lean proof.

From formal/lean run lake build Kotodama, then
lake env python3 -B ../../scripts/formal/kotodama_flow_mutations.py.
"""

from __future__ import annotations

import json
import re
import subprocess
import tempfile
from pathlib import Path

LEAN = Path(__file__).resolve().parents[2] / "formal/lean"
MODEL = LEAN / "Kotodama/FlowBudget.lean"
GUARDED = LEAN / "Kotodama/GuardedFlow.lean"
# Case, theorem, unique original fragment and replacement.
MUTATIONS = (
    ("CheaperArm", "path", "max (table l) (table r)", "min (table l) (table r)"),
    ("SkipResume", "path", "table child + table resume", "table child + 0 * table resume"),
    ("LoseOwnPrice", "path", "own pc + rest table", "0 * own pc + rest table"),
    ("FreeJump", "path", "| .next n => table n", "| .next n => 0 * table n"),
    ("Overspend", "compose", "x.spend + y.spend", "x.spend + y.spend + y.spend"),
    (
        "LosePriorPeak",
        "compose",
        "max x.reserve (x.spend + y.reserve)",
        "min x.reserve (x.spend + y.reserve)",
    ),
    ("ResumeTrap", "prefix_failed", "else x\n", "else y\n"),
    (
        "PublishReject",
        "execution",
        "if (measure t).ok && accepted",
        "if (measure t).ok || accepted",
    ),
    (
        "ShortPay",
        "execution",
        "out.balance + (measure t).spend = start",
        "out.balance + (measure t).spend + 1 = start",
    ),
    ("BadPrep", "prep", "fee.getD 0 ≤ price", "fee.getD 0 ≤ price + 1"),
    (
        "SpendAgain",
        "replay_exact",
        "then replay limit r first.balance",
        "then replay limit r start",
    ),
    ("PayOnFailure", "replay_exact", "if first.outcome = .success", "if first.outcome = .trap"),
    (
        "CoverAll",
        "funded_iff",
        "(measure l).ok = true → Funded r",
        "(measure l).ok = false → Funded r",
    ),
    ("Surplus", "direct", "signed - budget + out.balance", "signed - budget + out.balance + 1"),
    (
        "DoublePlan",
        "direct",
        "before + (measure root).spend + recordGas",
        "before + actual + (measure root).spend + recordGas",
    ),
    (
        "ForgetExit",
        "frame_price",
        "(measure leave).reserve ≤ boundary)\n    (child",
        "0 * (measure leave).reserve ≤ boundary)\n    (child",
    ),
    (
        "EarlyValidation",
        "child_trap",
        ".seq enter (.seq body leave)",
        ".seq enter (.seq leave body)",
    ),
    (
        "FreeReturn",
        "returned_charge",
        "(measure body).spend + (measure leave).spend",
        "(measure body).spend + 0 * (measure leave).spend",
    ),
    ("IgnoreFrame", "direct", "pre + boundary + table pc", "pre + 0 * boundary + table pc"),
    (
        "NetPeak",
        "returned_net",
        "(measure t).spend ≤ table pc := by",
        "(measure t).reserve ≤ table pc := by",
    ),
    (
        "SpareUnit",
        "returned_net",
        "(measure t).reserve ≤ start ∧\n    (replay limit",
        "(measure t).reserve + 1 ≤ start ∧\n    (replay limit",
    ),
    ("FullCharge", "net_exact", "⟨m.spend, m.spend, m.ok⟩", "⟨m.reserve, m.reserve, m.ok⟩"),
    ("WrongFloor", "direct", "3465034 + 65536 + pre", "3465034 + 0 + pre"),
)
GUARD_MUTATIONS = (
    ("AbortFallthrough", "checked", "(.ret, 5 + 16 + 65536)", "(next, 5 + 16 + 65536)"),
    ("DropDescriptor", "checked", "5 + 16 + 65536", "5 + 16 + 65535"),
    (
        "SkipChild",
        "checked",
        "(.call target (pc + 1), 2 + privateFrame)",
        "(next, 2 + privateFrame)",
    ),
    (
        "LostResume",
        "checked",
        "(.call target (pc + 1), 2 + privateFrame)",
        "(.next target, 2 + privateFrame)",
    ),
    ("WrongGuard", "checked", "(.branch (pc + 1) target, 1)", "(.next (pc + 1), 1)"),
    ("DropFrame", "checked", "2 + privateFrame", "2 + privateFrame - 1"),
    ("WrongJumpBase", "checked", "destination pc word 19", "destination (pc + 1) word 19"),
    ("WrongNumeric", "checked", "5 + 2116", "5 + 2115"),
    ("UnderFundPublication", "checked", "5 + 16 + 1048576", "5 + 16 + 1048575"),
    ("ZeroSecondArm", "checked", "(.branch (pc + 1) target, 1)", "(.next target, 1)"),
)
PROOF_ERRORS = (
    "unsolved goals",
    "omega could not prove the goal",
    "Application type mismatch",
    "Type mismatch",
    "Tactic `rfl` failed",
)


def mutate(source: str, old: str, new: str) -> str:
    """Make one change, refusing drift of the reviewed source fragment."""
    if old == new or source.count(old) != 1:
        raise ValueError(f"expected one distinct mutation of {old!r}")
    return source.replace(old, new)


def theorem_lines(source: str, theorem: str) -> range:
    """Locate only the proof body of a top-level declaration in the model."""
    lines = source.splitlines()
    (index,) = [i for i, line in enumerate(lines) if line.startswith(f"theorem {theorem} ")]
    end = next(
        (i for i in range(index + 1, len(lines)) if re.match(r"^\S", lines[i])), len(lines)
    )
    for i in range(index, end):
        if ":= by" in lines[i]:
            return range(i + 1, end + 1)
    raise ValueError(f"missing proof for {theorem}")


def rejected(
    path: Path, source: str, theorem: str, result: subprocess.CompletedProcess[str]
) -> bool:
    """Compiler or environment failures are not proof failures."""
    if result.returncode != 1 or result.stderr:
        return False
    lines = theorem_lines(source, theorem)
    messages = [json.loads(line) for line in result.stdout.splitlines()]
    return any(
        message["severity"] == "error"
        and Path(message["fileName"]) == path
        and message["pos"]["line"] in lines
        and (
            message["data"].startswith("Tactic `decide` proved that the proposition")
            and message["data"].endswith("is false")
            if theorem == "checked"
            else message["data"].startswith(PROOF_ERRORS)
        )
        for message in messages
    )


def check_model(model: Path, mutations: tuple[tuple[str, str, str, str], ...]) -> None:
    """Check the unmodified model before testing the counterexamples."""
    original = model.read_text(encoding="utf-8")
    cmd = ["lean", "-DwarningAsError=true"]
    subprocess.run([*cmd, str(model)], cwd=LEAN, check=True)
    with tempfile.TemporaryDirectory(prefix="kotodama-flow-") as temp:
        for name, theorem, old, new in mutations:
            source = mutate(original, old, new)
            path = Path(temp).resolve() / f"{name}.lean"
            path.write_text(source, encoding="utf-8")
            result = subprocess.run(
                [*cmd, "--json", str(path)], cwd=LEAN, capture_output=True, text=True
            )
            if not rejected(path, source, theorem, result):
                raise RuntimeError(
                    f"{name} did not fail the proof of {theorem} as expected "
                    f"(exit {result.returncode})\n{result.stdout}\n{result.stderr}"
                )
            print(f"{name} rejected by {theorem}", flush=True)


def check() -> None:
    """Exercise both the abstract budget and the concrete emitted instruction graph."""
    check_model(MODEL, MUTATIONS)
    check_model(GUARDED, GUARD_MUTATIONS)


if __name__ == "__main__":
    check()
