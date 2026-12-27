"""Regression tests for the FASTPQ dependency export gate."""

import json
import re
import subprocess
import sys
from pathlib import Path

import pytest

CHECK = Path(__file__).resolve().parents[2] / "formal/fastpq_ark/check_export.py"
HEADER = [
    {"meta": {}},
    {"in": 1, "str": {"pre": 0, "str": "Quot"}},
    {"in": 2, "str": {"pre": 1, "str": "sound"}},
    {"axiom": {"name": 2}},
    {"in": 3, "str": {"pre": 0, "str": "Result"}},
    {"thm": {"name": 3}},
]


def run_export(tmp_path, roots, records):
    path = tmp_path / "proofs.ndjson"
    path.write_text("".join(json.dumps(r) + "\n" for r in records), encoding="utf-8")
    return subprocess.run(
        [sys.executable, "-B", str(CHECK), str(path), *roots],
        text=True,
        capture_output=True,
        check=False,
    )


def test_all_roots_required(tmp_path):
    assert run_export(tmp_path, ["Result"], HEADER).returncode == 0
    assert run_export(tmp_path, [], HEADER).returncode != 0
    for invalid in [["Result", "Missing"], ["Quot.sound"]]:
        result = run_export(tmp_path, invalid, HEADER)
        assert result.returncode != 0
        assert "missing theorem" in result.stderr


def test_export_covers_the_lean_axiom_audit():
    """Every theorem in the Lean audit must reach the empty-kernel replay."""
    verified = CHECK.with_name("Verified.lean").read_text(encoding="utf-8")
    script = CHECK.with_name("check.sh").read_text(encoding="utf-8")
    audit = verified.split("for name in [", 1)[1].split("] do", 1)[0]
    audited = {"Fastpq.Security." + n for n in re.findall(r"``([\w.]+)", audit)}
    exported = script.split("roots=(", 1)[1].split(")", 1)[0].split()
    assert "Fastpq.Security.Curve.proved" in audited
    assert set(exported) == audited
    assert len(exported) == len(audited)


@pytest.mark.parametrize(
    "name",
    [
        {"str": {"pre": 0, "str": "Quot.sound"}},
        {"str": {"pre": 0, "str": "other"}},
        {"num": {"pre": 1, "i": 42}},
    ],
)
def test_axiom_uses_exact_name_components(tmp_path, name):
    result = run_export(
        tmp_path, ["Result"], HEADER + [{"in": 4, **name}, {"axiom": {"name": 4}}]
    )
    assert result.returncode != 0
    assert "unexpected axiom" in result.stderr


def test_supplementary_exports_cover_audit():
    """All supplementary modules must be replayed with all audited roots."""
    script = CHECK.with_name("check.sh").read_text(encoding="utf-8")
    commands = script.replace("\\\n", " ").splitlines()
    calls = [line.split() for line in commands if line.startswith("replay_roots ")]
    assert calls[0] == ["replay_roots", "Verified", '"${roots[@]}"']
    assert [call[1] for call in calls[1:-5]] == [
        "Fastpq.Security.TraceAcceptance",
        "Fastpq.Security.RawProjector",
        "Fastpq.Security.CompiledVerifier",
        "Fastpq.Security.ObserverRouting",
        "Fastpq.Security.Implementation",
        "Fastpq.Security.NoritoScopeOrder",
        "Fastpq.Security.MirChecked",
        "Fastpq.Security.ExecutionPath",
        "Fastpq.Security.AdmittedGame",
        "Fastpq.Security.Payment",
    ]
    modules = ("CompiledBounds", "Linked", "Machine", "Authorized", "Authenticated")
    for module, call in zip(modules, calls[-5:], strict=True):
        combined = CHECK.with_name(module + ".lean").read_text(encoding="utf-8")
        bounds = re.findall(rf"^#print axioms ({module}[.][a-z_]+)$", combined, re.M)
        endpoints = ("classical", "quantum") if module in ("Machine", "Authorized") else ("classical", "quantum", "coherent")
        if module == "Authenticated":
            endpoints = ("resource_event", "classical", "quantum")
        assert bounds == [f"{module}.{name}" for name in endpoints]
        assert call == ["replay_roots", module, *["Fastpq.Security." + n for n in bounds]]
    audit = (CHECK.parents[1] / "lean/tools/FastpqSecurityAudit.lean").read_text(encoding="utf-8")
    extra = audit.split("-- Acceptance for all allowed callback orders", 1)[1]
    expected = ["Fastpq.Security." + n for n in re.findall(r"^#print axioms ([\w.]+)$", extra, re.M)]
    assert len(expected) == len(set(expected)) == 530
    assert [name for call in calls[1:-5] for name in call[2:]] == expected
