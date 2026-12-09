"""The unchanged seed and compaction proofs must reject wrong Rust weight reads."""

import importlib
import json
import os
import re
import subprocess
from pathlib import Path

import pytest


ROOT = Path(__file__).resolve().parents[2]
LEAN = ROOT / "formal/lean"


@pytest.fixture(scope="module")
def lean_path():
    # The proof probes below import their own generated module. Build their
    # shared algebra dependency with this project's pinned toolchain.
    subprocess.run(["lake", "build", "Sumeragi.AvailabilitySystematicWeights"], cwd=LEAN, check=True)
    return subprocess.check_output(["lake", "env", "printenv", "LEAN_PATH"], cwd=LEAN, text=True).strip()


def replace_once(source, old, new):
    assert source.count(old) == 1, old
    return source.replace(old, new)


def check_proof(proof, rules_file, rules, lean_path):
    rules_file.write_text(rules)
    search_path = f"LEAN_PATH={rules_file.parent}{os.pathsep}{lean_path}"
    lean = ["lake", "env", "env", search_path, "lean", f"--root={rules_file.parent}"]
    subprocess.run([*lean, "-o", rules_file.with_suffix(".olean"), rules_file],
                   cwd=LEAN, check=True, capture_output=True, text=True)
    return subprocess.run([*lean, "--json", proof], cwd=LEAN, capture_output=True, text=True)


def theorem_span(source, theorem):
    lines = source.splitlines()
    first = next(i for i, line in enumerate(lines, 1) if line.startswith(f"private theorem {theorem} "))
    next_decl = re.compile(r"^(?:private )?(?:theorem|def|structure|end)\b")
    end = next((i for i, line in enumerate(lines[first:], first + 1) if next_decl.match(line)), len(lines) + 1)
    return range(first, end)


@pytest.mark.parametrize(("owner", "old", "new", "module", "invariant"), [
    pytest.param("RS16", "weights[i - 1]", "weights[i - 2]", "AvailabilitySeedBuffer",
                 "fill_prefix", id="systematic-predecessor"),
    pytest.param("COMPACT", "weights[index],", "weights[slot],", "AvailabilityWeightCompaction",
                 "retainedLoop", id="retained-source-index"),
])
def test_wrong_rust_read_breaks_the_weight_proof(owner, old, new, module, invariant,
                                                monkeypatch, tmp_path, lean_path):
    monkeypatch.syspath_prepend(str(ROOT / "scripts/formal"))
    adapter = importlib.import_module("sumeragi_weight_refinement")
    original = adapter.load_sources()
    path = getattr(adapter, owner)
    mutated = {**original, path: replace_once(original[path], old, new)}
    baseline = adapter.generate(original)
    changed = adapter.generate(mutated)
    assert changed != baseline

    # A fresh root module prevents Lake from resolving the checked-in rules in
    # preference to the generated rules under test. The theorem text is identical.
    rules_file = tmp_path / "RulesUnderTest.lean"
    proof_file = tmp_path / f"{module}.lean"
    source = replace_once((LEAN / "Sumeragi" / proof_file.name).read_text(),
                          "import Sumeragi.AvailabilityWeightRules", "import RulesUnderTest")
    proof_file.write_text(source)
    proof_lines = theorem_span(source, invariant)
    positive = check_proof(proof_file, rules_file, baseline, lean_path)
    assert positive.returncode == 0, positive.stdout + positive.stderr
    negative = check_proof(proof_file, rules_file, changed, lean_path)
    assert negative.returncode != 0

    # Missing imports and invalid generated syntax cannot satisfy the negative
    # control. Require a failed proof step in the universal buffer invariant.
    messages = [json.loads(line) for line in negative.stdout.splitlines() if line.strip()]
    assert any(msg["severity"] == "error" and msg["pos"]["line"] in proof_lines
               and re.search(r"type mismatch|unsolved goals|\btactic\b[^\n]*\bfailed\b", msg["data"], re.I)
               for msg in messages), negative.stdout + negative.stderr
