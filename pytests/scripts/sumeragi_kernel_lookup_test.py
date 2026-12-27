"""Check the unchanged universal lookup theorems against real Rust table mutations."""

import importlib
import json
from pathlib import Path
import re
import shutil
import subprocess

from sumeragi_weight_kernel_test import check_proof, replace_once


ROOT = Path(__file__).resolve().parents[2]
LEAN = ROOT / "formal/lean"


def theorem_lines(source, theorem):
    """Lean JSON error positions must fall inside the expected statement or proof."""
    start = re.search(rf"^(?:private )?theorem {theorem}\b", source, re.M)
    assert start
    end = re.search(r"^(?:private )?(?:theorem|def|structure|end)\b", source[start.end():], re.M)
    assert end
    first_line = source.count("\n", 0, start.start()) + 1
    after_line = source.count("\n", 0, start.end() + end.start()) + 1
    return range(first_line, after_line)


def test_changed_rust_operands_break_lookup_proofs(tmp_path, monkeypatch):
    # WordProduct and KernelProducts use canonical production operands. Only the
    # lookup layer consumes substituted rules, so its errors isolate table use.
    subprocess.run(["lake", "build", "Sumeragi.AvailabilityKernelProducts",
                    "Sumeragi.AvailabilityCompactPair"], cwd=LEAN, check=True)
    lean_path = subprocess.check_output(["lake", "env", "printenv", "LEAN_PATH"],
                                        cwd=LEAN, text=True).strip()
    # Keep the freshly built canonical table primitives fixed across all probes.
    # The checkout can be building the same modules while these proofs run.
    module_dir = tmp_path / "Sumeragi"
    module_dir.mkdir()
    def snapshot(name):
        target = module_dir / f"{name}.olean"
        if target.exists():
            return
        shutil.copyfile(LEAN / ".lake/build/lib/lean/Sumeragi" / target.name, target)
        module_source = (LEAN / "Sumeragi" / f"{name}.lean").read_text()
        for dependency in re.findall(r"^import Sumeragi\.(\w+)$", module_source, re.M):
            snapshot(dependency)

    snapshot("AvailabilityKernelProducts")
    snapshot("AvailabilityCompactPair")
    monkeypatch.syspath_prepend(str(ROOT / "scripts/formal"))
    adapter = importlib.import_module("sumeragi_kernel_refinement")
    sources = adapter.load_sources()
    rules_file = tmp_path / "RulesUnderTest.lean"
    probe = tmp_path / "LookupProbe.lean"
    source = (LEAN / "Sumeragi/AvailabilityKernelLookup.lean").read_text()
    assert "KernelRules." in source
    source = "import RulesUnderTest\n" + source.replace("KernelRules.", "ProbeRules.")
    probe.write_text(source)

    def isolated_rules(inputs):
        generated = adapter.generate(inputs)
        assert generated.count("Sumeragi.Availability.KernelRules") == 2
        return generated.replace("Sumeragi.Availability.KernelRules", "Sumeragi.Availability.ProbeRules")

    baseline = isolated_rules(sources)
    positive = check_proof(probe, rules_file, baseline, lean_path)
    assert positive.returncode == 0, positive.stdout + positive.stderr
    for old, new, theorem in [
        ("high: products::<256>(&basis, 8)", "high: products::<256>(&basis, 7)", "byteMul_correct"),
        ("high & 0x0F, high >> 4", "high & 0x07, high >> 4", "nibble_indices"),
        ("table[5][nibbles[1]]", "table[5][nibbles[0]]", "high_result"),
    ]:
        rust = replace_once(sources[adapter.KERNEL], old, new)
        mutated = isolated_rules(sources | {adapter.KERNEL: rust})
        assert mutated != baseline
        negative = check_proof(probe, rules_file, mutated, lean_path)
        messages = [json.loads(line) for line in negative.stdout.splitlines() if line.strip()]
        span = theorem_lines(source, theorem)
        assert negative.returncode != 0
        assert any(
            message["severity"] == "error" and message["pos"]["line"] in span
            and re.search(r"type mismatch|unsolved goals|\btactic\b[^\n]*failed|omega could not prove",
                          message["data"], re.I)
            for message in messages
        ), f"{theorem}: {negative.stdout}{negative.stderr}"
