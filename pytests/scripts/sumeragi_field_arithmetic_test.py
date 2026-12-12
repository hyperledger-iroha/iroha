"""Check the RS16 constructor and reader proofs against changed Rust field operations."""

import importlib
import json
import re
import subprocess
from pathlib import Path

import pytest

from sumeragi_kernel_lookup_test import theorem_lines
from sumeragi_weight_kernel_test import check_proof, replace_once


ROOT = Path(__file__).resolve().parents[2]
LEAN = ROOT / "formal/lean"


@pytest.mark.parametrize(("module", "mutations"), [
    ("AvailabilityFieldTableBuild", [
        ("FIELD_POLY: u32 = 0x1_100B", "FIELD_POLY: u32 = 0x1_100D", "next_eq_mulX"),
    ]),
    ("AvailabilityFieldArithmetic", [
        ("exp[log_a + log_b]", "exp[log_a ^ log_b]", "mul_correct"),
        ("exp[ORDER_MINUS_ONE - log_v]", "exp[ORDER_MINUS_ONE + log_v]", "inv_correct"),
        ("exp[exp % ORDER_MINUS_ONE]", "exp[exp / ORDER_MINUS_ONE]", "pow_correct"),
    ]),
])
def test_changed_rust_field_operations(tmp_path, monkeypatch, module, mutations):
    subprocess.run(["lake", "build", f"Sumeragi.{module}"], cwd=LEAN, check=True)
    lean_path = subprocess.check_output(["lake", "env", "printenv", "LEAN_PATH"],
                                        cwd=LEAN, text=True).strip()
    monkeypatch.syspath_prepend(str(ROOT / "scripts/formal"))
    adapter = importlib.import_module("sumeragi_field_refinement")
    inputs = adapter.load_sources()
    rules_file = tmp_path / "FieldRulesUnderTest.lean"
    proof = tmp_path / f"{module}.lean"

    # The unchanged target proof consumes the regenerated rules. Its dependencies
    # retain the canonical constructor, generator cycle and polynomial multiplier.
    original = (LEAN / "Sumeragi" / proof.name).read_text()
    source = "import FieldRulesUnderTest\n" + original.replace("FieldRules.", "TestRules.")
    proof.write_text(source)

    def isolated_rules(inputs):
        rules = adapter.generate(inputs)
        assert rules.count("Sumeragi.Availability.FieldRules") == 2
        return rules.replace("Sumeragi.Availability.FieldRules", "Sumeragi.Availability.TestRules")

    canonical = isolated_rules(inputs)
    positive = check_proof(proof, rules_file, canonical, lean_path)
    assert positive.returncode == 0, positive.stdout + positive.stderr
    for old, new, theorem in mutations:
        rust = replace_once(inputs[adapter.RS16], old, new)
        changed = isolated_rules({**inputs, adapter.RS16: rust})
        assert changed != canonical
        negative = check_proof(proof, rules_file, changed, lean_path)
        assert negative.returncode != 0
        span = theorem_lines(source, theorem)
        messages = [json.loads(line) for line in negative.stdout.splitlines() if line.strip()]
        assert any(m["severity"] == "error" and m["pos"]["line"] in span
                   and re.search(r"type mismatch|unsolved goals|tactic [^\n]*failed|omega could not prove",
                                 m["data"], re.I) for m in messages), negative.stdout + negative.stderr
