"""Exercise the documentation report on temporary source trees with Python 3.11+ and pytest."""

from collections import Counter
from pathlib import Path
from subprocess import CompletedProcess

import pytest

from scripts import inventory_missing_docs as inventory


def test_inventory_reads_each_manifest_and_entry_point_once(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    files = {
        "Cargo.toml": "[workspace]",
        "vendor/skip/Cargo.toml": "[package]",
        "target-debug/skip/Cargo.toml": "[package]",
        "b/Cargo.toml": "[package]\nname = 'partly-edited'\nbroken = [",
        "b/src/lib.rs": "\n" * 80 + "//! too late",
        "b/tests/skip.rs": "// allow(missing_docs)",
        "a/Cargo.toml": "[package]\nname = 'a#1'",
        "a/src/lib.rs": "pub fn f() {}",
        "a/src/main.rs": "\n" * 79 + '#![doc = "last accepted line"]\n  // allow ( missing_docs ) ',
        "no-src/Cargo.toml": "[package]",
    }
    for name, text in files.items():
        path = tmp_path / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")
    manifests = "\n".join(name for name in files if name.endswith("Cargo.toml"))
    monkeypatch.setattr(inventory, "ROOT", tmp_path)
    monkeypatch.setattr(
        inventory.subprocess, "run", lambda *a, **kw: CompletedProcess(a, 0, stdout=manifests)
    )
    reads = Counter()
    read_text = Path.read_text

    def counted_read(path: Path, **kwargs: str) -> str:
        reads[path] += 1
        return read_text(path, **kwargs)

    monkeypatch.setattr(Path, "read_text", counted_read)
    entries, crates_scanned = inventory.build_inventory()
    assert crates_scanned == 3
    assert max(reads.values()) == 1
    assert [(e["name"], e["missing_crate_docs"]) for e in entries] == [
        ("a#1", False),
        ("partly-edited", True),
    ]
    assert entries[0]["allow_missing_docs"] == [
        {"path": str(Path("a/src/main.rs")), "line": 81, "context": "// allow ( missing_docs )"}
    ]
    report = tmp_path / "report.md"
    inventory.write_markdown(report, entries, crates_scanned)
    summary = report.read_text(encoding="utf-8")
    assert "- Crates scanned: 3\n" in summary
    assert "- Missing crate-level docs: 1\n" in summary
    assert "- `allow(missing_docs)` occurrences: 1\n" in summary


def test_clean_inventory_has_no_entries_section(tmp_path: Path) -> None:
    report = tmp_path / "report.md"
    inventory.write_markdown(report, [], 3)
    text = report.read_text(encoding="utf-8")
    assert "The inventory is clean" in text
    assert "## Entries" not in text
