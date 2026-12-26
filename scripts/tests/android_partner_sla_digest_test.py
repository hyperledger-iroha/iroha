"""Exercise the Android digest with synthetic local files under Python 3.11+ and pytest."""

import json
from pathlib import Path

import pytest

from scripts import android_partner_sla_digest as digest


def test_markdown_uses_the_same_header_with_or_without_sessions(tmp_path: Path) -> None:
    header = (
        "| Partner | Session Date | Ack | Blackouts | SLA Overrides | Action Items | Notes |\n"
        "|--------|--------------|-----|-----------|---------------|--------------|-------|\n"
    )
    session = digest._record_from_json(
        {"sla_overrides": ["Sample"], "action_items": ["Review"]},
        "Demo",
        tmp_path / "2026-01-03",
    )
    assert digest.render_markdown_table([]) == header
    assert digest.render_markdown_table([session]) == (
        header + "| Demo | 2026-01-03 | ❌ | — | Sample | Review | — |\n"
    )
    assert session.sla_overrides[0] != digest.SLAOverride("Sample", "")
    assert session.action_items[0] != digest.ActionItem("Review")


def test_cli_preserves_nested_fields_and_optional_summary_links(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    directory = tmp_path / "inputs" / "Demo" / "2026-01-03"
    directory.mkdir(parents=True)
    data = {
        "acknowledged": True,
        "sla_overrides": [{"class": "Trial", "value": "1h"}],
        "action_items": [{"text": "Review", "owner": "Example"}],
    }
    (directory / "session.json").write_text(json.dumps(data), encoding="utf-8")
    monkeypatch.setenv("ANDROID_SLA_SESSIONS_ROOT", str(tmp_path / "inputs"))
    output = tmp_path / "out" / "digest.json"
    assert digest.main(["--format", "json", "--out", str(output)]) == 0
    [record] = json.loads(output.read_text(encoding="utf-8"))
    assert record["source"] == str(directory)
    assert record["sla_overrides"] == [{"title": "Trial", "commitment": "1h", "notes": None}]
    assert record["action_items"] == [{"description": "Review", "owner": "Example", "due": None}]
    args = ["--format", "summary", "--release-calendar", "", "--release-ack-log", "log"]
    assert digest.main(args) == 0
    summary = capsys.readouterr().out
    assert "Release calendar packet" not in summary
    assert "Acknowledgement log: log\n" in summary
    assert summary.endswith("  - Demo: Review (owner: Example)\n")
