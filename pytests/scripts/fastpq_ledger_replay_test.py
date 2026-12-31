"""Keep the ledger source embedding and replay harness tied to their Rust items."""

import importlib
from pathlib import Path
import sys

import pytest


@pytest.fixture
def ledger(monkeypatch):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
    return importlib.import_module("fastpq_ledger_replay")


def test_copied_items(ledger):
    s = ledger.LEAN.read_text()
    ledger.check(s)
    assert ledger.extracted() in s
    for path, name in ((ledger.TX, ledger.VISITOR), (ledger.STORAGE, ledger.READ)):
        raw = ledger.body(path, name)
        assert ledger.grammar(raw) in s
        assert raw in ledger.function(path, name)
    with pytest.raises(ValueError):
        ledger.grammar("hidden_macro!(@)")


@pytest.mark.parametrize("old,new", [
    ("height < latest .height", "height != latest .height"),
    ("history .get(key) .filter", "history .get(key) .copied() .filter"),
    ("!undo_latest", "undo_latest"),
    ("visit(carrier, alias)", "visit(alias, carrier)"),
    ("Some(carrier)", "Some(new_name)"),
    ("-- BEGIN ledger-source", "-- unknown"),
    ("-- END ledger-source", "-- END ledger-source\n-- END ledger-source"),
])
def test_stale_embedding_rejected(ledger, old, new):
    s = ledger.LEAN.read_text()
    assert old in s
    with pytest.raises(ValueError):
        ledger.check(s.replace(old, new))


def test_unbalanced_or_ambiguous_item(ledger, tmp_path):
    p = tmp_path / "test.rs"
    for text in ("fn read() {", "fn read() {} fn read() {}"):
        p.write_text(text)
        with pytest.raises(ValueError):
            ledger.function(p, "read")


def test_source_fragments_compile_in_correct_shell(ledger):
    shell = ledger.rust_driver("let fixture = 2;")
    assert "let fixture = 2;" in shell
    assert "// @" not in shell
    assert "CARRIER_TEST" not in shell and "SIGNED_TEST" not in shell
    assert "BlockValidationError" not in shell
    assert shell.count("height.get() < expected_block_height") == 2
    for path, name in ((ledger.TX, ledger.VISITOR), (ledger.TX, "carrier_outer_identity"),
                       (ledger.STORAGE, ledger.READ), (ledger.BLOCK, "committed_transaction_heights")):
        assert ledger.body(path, name) in shell
    pub = ledger.body(ledger.STORAGE, "admit_publication")
    assert pub[pub.index("let previous_height ="):] in shell
    assert "sorted[unique] = sorted[index];" in shell
    # Both vectors come from one lookup of all keys, answered in input order.
    assert shell.count("transactions.get_each(&keys, pool)") == 1
    assert shell.count("fn get_each(&self, keys: &[Key], _pool: Option<&()>)") == 1


def test_projections_match(ledger):
    cases = ledger.fixtures()
    rust, lean = ledger.scenarios(cases)
    assert rust.count("trace(&mut s,") == lean.count("⟨Vector.replicate") == len(cases)
    assert "authorized:true" in rust and "authorized:false" in rust
    assert ".reveal" in lean and ".ballot" in lean
    assert "payload(128).try_hash_as_entrypoint" in rust
    assert "signed (payload 128)" in lean
    with pytest.raises(ValueError):
        ledger.project(("other", None, 0))


def test_cli_checks_before_comparison(ledger, monkeypatch, tmp_path):
    monkeypatch.setattr(sys, "argv", ["ledger-replay", "--check"])
    ledger.main()
    with pytest.raises(ValueError, match="unique"):
        ledger.compare(tmp_path)
    monkeypatch.setattr(sys, "argv", ["ledger-replay", "--compare", "--deps", str(tmp_path)])
    with pytest.raises(ValueError, match="unique"):
        ledger.main()


def test_lean_driver_calls_extracted_source(ledger):
    src = ledger.lean_driver("def uniqueFixture := 34")
    assert "def uniqueFixture := 34" in src
    for name in ["stagedKeys", "read", "before", "run"]:
        assert f"LedgerSource.{name}" in src
