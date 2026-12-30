"""Tests of the Lean instruction catalog checker."""

from __future__ import annotations

import importlib.util
import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location(
    "isi_catalog", ROOT / "scripts" / "formal" / "isi_catalog.py"
)
assert SPEC is not None and SPEC.loader is not None
isi_catalog = importlib.util.module_from_spec(SPEC)
sys.modules["isi_catalog"] = isi_catalog
sys.path.insert(0, str(ROOT / "scripts" / "formal"))
try:
    SPEC.loader.exec_module(isi_catalog)
finally:
    sys.path.pop(0)


def entry(wire: str, variant: str = "", kinds=("characterization", "effects", "authority", "witness"), axioms=()):
    """Build one catalog entry."""
    return {
        "wire": wire,
        "variant": variant,
        "model": "M.exec",
        "module": "Iroha.Isi.Family.File",
        "rust": ["path::item"],
        "facts": [
            {"kind": kind, "theorem": f"M.{kind}", "statement": "s", "axioms": list(axioms)}
            for kind in kinds
        ],
    }


def test_the_registry_is_read_without_its_test_entries():
    wires = isi_catalog.registered_wire_ids()
    assert "iroha.transfer" in wires
    assert not any(wire.startswith("test.") for wire in wires)


def test_boxed_variants_come_from_the_declarations():
    variants = isi_catalog.boxed_variants()
    assert variants["iroha.mint"] == ["Asset", "TriggerRepetitions"]
    assert "ClaimFee" in variants["iroha.kagemusha.wallet.ledger.v1"]
    economic = variants["iroha.governance.economics.execute.v1"]
    assert len(economic) == len(set(economic))
    assert {
        "CreateEconomicAttempt", "Apply", "Release", "Recover", "Civic", "Settlement", "SealClearing"
    } <= set(economic)
    assert set(variants) == {*isi_catalog.BOXES, *isi_catalog.OPERATIONS}
    assert all(variants.values())


def test_enum_variants_ignore_fields_attributes_and_comments():
    body = """
    /// First, { not a variant }.
    #[codec(index = 1)] A { x: Vec<(u8, B)>, y: C },
    #[cfg_attr(feature = "f", doc = "D, E")]
    F(G, H),
    J = 3,
}
enum Other { K }
"""
    assert isi_catalog.enum_variants(body) == ["A", "F", "J"]


def test_complete_coverage_has_no_problem():
    entries = [entry("a"), entry("b", "X"), entry("b", "Y")]
    assert isi_catalog.coverage_problems(entries, {"a": "A", "b": "B"}, {"b": ["X", "Y"]}) == []


def test_a_refused_instruction_needs_no_authority_or_witness():
    entries = [entry("a", kinds=("refusal", "effects"))]
    assert isi_catalog.coverage_problems(entries, {"a": "A"}, {}) == []


def test_missing_wrong_and_incomplete_entries_are_reported():
    entries = [
        entry("a", kinds=("characterization",)),
        entry("ghost"),
        entry("b", "X"),
        entry("c", kinds=("effects", "authority")),
        entry("d", kinds=("characterization", "effects")),
        entry("e", axioms=("sorryAx",)),
    ]
    entries[2]["facts"][0]["circular"] = True
    registered = {name: name for name in "abcdef"}
    text = "\n".join(isi_catalog.coverage_problems(entries, registered, {"b": ["X", "Y"]}))
    assert "a: no effect class" in text
    assert "ghost: not a registered instruction" in text
    assert "b/Y: variant is not in the catalog" in text
    assert "c: no characterization or refusal" in text
    assert "d: no authority theorem" in text
    assert "d: no success witness" in text
    assert "e: M.characterization uses sorryAx" in text
    assert "b/X: M.characterization is stated in terms of its own model" in text
    assert "f: not in the catalog" in text


def test_comments_do_not_hide_or_fake_forbidden_words():
    text = isi_catalog.strip_comments("/- sorry /- nested sorry -/ -/ theorem a := by\n  sorry -- sorry\n")
    assert len(isi_catalog.FORBIDDEN.findall(text)) == 1
    assert text.count("\n") == 2


def test_rust_items_end_at_their_closing_brace(tmp_path, monkeypatch):
    source = "fn other() {}\nimpl Execute for Log {\n    fn execute() { \"}\" }\n}\nfn after() {}\n"
    (tmp_path / "file.rs").write_text(source, encoding="utf-8")
    monkeypatch.setattr(isi_catalog, "ROOT", tmp_path)
    path, line, text = isi_catalog.rust_item("file.rs::impl Execute for Log")
    assert (path, line) == ("file.rs", 2)
    assert text.startswith("impl Execute for Log") and text.rstrip().endswith("}")
    assert "after" not in text


def test_constant_anchor_reaches_the_last_record_and_excludes_the_next_item(tmp_path, monkeypatch):
    declaration = 'pub(crate) const ROWS: [Row; 2] = [\n'
    body = '    Row { label: r#"];"#, bytes: [1; 4] },\n    /* ]; */ Row { label: "b", bytes: [2; 4] },\n];\n'
    path = tmp_path / "file.rs"
    path.write_text(declaration + body + "fn after() {}\n", encoding="utf-8")
    monkeypatch.setattr(isi_catalog, "ROOT", tmp_path)
    anchor = "file.rs::const ROWS:"
    _, _, text = isi_catalog.rust_item(anchor)
    assert text == declaration + body
    path.write_text(text.replace("[2; 4]", "[3; 4]"), encoding="utf-8")
    assert isi_catalog.digest(isi_catalog.rust_item(anchor)[2]) != isi_catalog.digest(text)
    for broken in ("    Row { bytes: [0; 4] },\n", "  (];\n"):
        path.write_text(declaration + broken, encoding="utf-8")
        with pytest.raises(isi_catalog.CatalogError, match="constant"):
            isi_catalog.rust_item(anchor)


def test_retired_profile_anchor_includes_all_three_stamps():
    _, _, text = isi_catalog.rust_item("crates/iroha_core/src/runtime/retired_host_profile.rs::const STAMPS:")
    assert text.count("Stamp {") == 3 and text.rstrip().endswith("];")
    assert "fn stamped_on" not in text


def test_layout_does_not_change_a_digest():
    assert isi_catalog.digest("fn a() {\n    b();\n}") == isi_catalog.digest("fn a() { b(); }")
    assert isi_catalog.digest("fn a() { b(); }") != isi_catalog.digest("fn a() { c(); }")


def test_test_items_are_not_production_writes():
    source = "#[cfg(test)]\nmod tests {\n    fn f(w: W) { w.assets.insert(1, 2); }\n}\nfn g(w: W) { w.assets.remove(1); }\n"
    text = isi_catalog.cut_tests(source)
    assert len(isi_catalog.WRITE_PATTERNS["balance"].findall(text)) == 1


def test_the_report_counts_theorems_and_groups_families():
    report = isi_catalog.build_report([entry("a"), entry("b", "X")], {"a": "A", "b": "B", "c": "C"})
    assert report["schema"] == "iroha.proof_report.v1"
    assert report["subject"]["covered"] == 2
    assert report["totals"]["proved"] == 8
    assert [unit["name"] for unit in report["units"]] == ["a", "b/X"]
    assert all(unit["kind"] == "Family" for unit in report["units"])


def test_catalog_import_order_is_case_sensitive_by_component(tmp_path, monkeypatch):
    monkeypatch.setattr(isi_catalog, "LEAN", tmp_path)
    modules = tmp_path / "Iroha" / "Isi"
    (modules / "AXT").mkdir(parents=True)
    for name in ("Asset.lean", "AXT.lean", "AXT/Spend.lean"):
        (modules / name).touch()
    assert isi_catalog.root_module().splitlines() == [
        "import Iroha.Core.Witness",
        "import Iroha.Isi.AXT.Spend",
        "import Iroha.Isi.AXT",
        "import Iroha.Isi.Asset",
    ]


def test_ledger_write_sites_use_repository_paths(tmp_path, monkeypatch):
    monkeypatch.setattr(isi_catalog, "ROOT", tmp_path)
    source = tmp_path / "crates" / "iroha_core" / "src" / "ledger.rs"
    source.parent.mkdir(parents=True)
    source.write_text("fn apply() { state.assets.insert(id, amount); }", encoding="utf-8")
    assert isi_catalog.write_sites() == [
        {"file": "crates/iroha_core/src/ledger.rs", "kind": "balance", "count": 1}
    ]


def test_only_refresh_writes_the_root_module(tmp_path, monkeypatch, capsys):
    lean = tmp_path / "formal/lean"
    (lean / "Iroha/Isi/Family").mkdir(parents=True)
    (lean / "Iroha/Isi/Family/File.lean").write_text("", encoding="utf-8")
    (lean / "lean-toolchain").write_text("leanprover/lean4:v4.0.0\n", encoding="utf-8")
    root = lean / "Iroha.lean"
    root.write_text("import Iroha.Core.Witness\n", encoding="utf-8")
    (tmp_path / "file.rs").write_text("fn item() {}\n", encoding="utf-8")
    catalog = [{**entry("a"), "rust": ["file.rs::fn item"]}]
    for name, value in {
        "ROOT": tmp_path,
        "LEAN": lean,
        "ANCHORS": lean / "anchors.json",
        "REPORT": lean / "report.json",
        "registered_wire_ids": lambda: {"a": "A"},
        "boxed_variants": lambda: {},
        "write_sites": lambda: {},
        "export_entries": lambda build: catalog,
    }.items():
        monkeypatch.setattr(isi_catalog, name, value)

    def files():
        return {path: path.read_bytes() for path in tmp_path.rglob("*") if path.is_file()}

    before = files()
    for arguments in (["--check"], []):
        assert isi_catalog.main(arguments) == 1
        assert "Iroha.lean does not import exactly the instruction modules" in capsys.readouterr().err
        assert files() == before
    assert isi_catalog.main(["--refresh"]) == 0
    assert root.read_bytes() == b"import Iroha.Core.Witness\nimport Iroha.Isi.Family.File\n"
    for generated in (lean / "anchors.json", lean / "report.json"):
        raw = generated.read_bytes()
        assert raw.endswith(b"\n") and b"\r" not in raw
    refreshed = files()
    assert isi_catalog.main(["--check"]) == 0
    assert files() == refreshed
    root.unlink()
    assert isi_catalog.main(["--check"]) == 1
    assert not root.exists()
