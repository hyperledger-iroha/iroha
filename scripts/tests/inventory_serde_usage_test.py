"""Exercise the workspace usage report with Python 3.11+, pytest and local fixtures."""

from scripts import inventory_serde_usage as report


def test_scan_preserves_line_numbers_repeated_hits_and_scope(tmp_path, monkeypatch):
    monkeypatch.setattr(report, "REPO_ROOT", tmp_path)
    src = tmp_path / "crates" / "app"
    src.mkdir(parents=True)
    (src / "lib.rs").write_text("  // serde::skip\n\n  use serde::Serialize;\n")
    (src / "bad.rs").write_bytes(b"\xff")
    (src / "target").mkdir()
    (src / "target" / "ignored.rs").write_text("serde_json")
    (src / "Cargo.toml").write_text('[features]\na = ["serde", "serde"]\n')
    (tmp_path / "Cargo.toml").write_text('[dev-dependencies]\nserde = "1"\n')
    matches = report.collect_inventory(())
    assert [(m.kind, m.line, m.allowed) for m in matches] == [
        ("feature:serde", 2, False), ("feature:serde", 2, False),
        ("path", 3, False), ("use", 3, False), ("dev-dependencies:serde", 2, True),
    ]
    assert report.summarize(matches) == {
        "total": 5, "flagged": 4, "by_scope": {"prod": 5},
        "by_category": {"feature": 2, "source": 2, "dependency": 1},
    }
    output = tmp_path / "report.md"
    report.write_markdown(output, matches, (), "scan")
    text = output.read_text(encoding="utf-8")
    assert "Flagged (production) matches: **4**" in text
    assert "Allowed by scope counts — prod: 1" in text


def test_cargo_dependency_reason_precedence(tmp_path, monkeypatch):
    monkeypatch.setattr(report, "REPO_ROOT", tmp_path)
    path = tmp_path / "tests" / "Cargo.toml"
    path.parent.mkdir()
    path.write_text('[dependencies]\nserde = "1"\n[build-dependencies]\nserde_json = "1"')
    assert [m.reason for m in report.scan_cargo_toml(path, ())] == [
        "non-production scope", "build-dependencies usage",
    ]
    assert [m.reason for m in report.scan_cargo_toml(path, ("tests/",))] == [
        "allowlisted crate", "allowlisted crate",
    ]
