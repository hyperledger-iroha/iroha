"""Ministry head requests move from the release script into local publisher state."""

from __future__ import annotations

import json
from pathlib import Path

import pytest

from scripts.ministry import publisher_head_updater, transparency_release


def queued_request(governance_dir: Path) -> Path:
    """Write one head request with the release script's own helper."""
    return transparency_release.write_head_update_request(
        queue_dir=governance_dir / "publisher" / "head_requests" / "ministry_transparency",
        quarter="2026-Q3",
        generated_at="2026-10-07T00:00:00+00:00",
        generated_at_slug="20261007T000000Z",
        sorafs_cid_hex="ab" * 32,
        head_name=transparency_release.DEFAULT_HEAD_NAME,
        manifest_path=Path("manifest.json"),
        checksums_path=Path("checksums.sha256"),
        action_path=Path("action.json"),
        dashboards_git_sha=None,
        note=None,
    )


def test_head_request_updates_state_log_and_queue(tmp_path: Path) -> None:
    request = queued_request(tmp_path)
    publisher = tmp_path / "publisher"

    assert publisher_head_updater.main(["--governance-dir", str(tmp_path), "--dry-run"]) == 0
    assert request.is_file()
    assert not (publisher / "heads").exists()

    assert publisher_head_updater.main(["--governance-dir", str(tmp_path)]) == 0
    assert not request.exists()
    assert (request.parent / "processed" / request.name).is_file()
    state = json.loads(
        (publisher / "heads" / "ministry-transparency.latest.json").read_text(encoding="utf-8")
    )
    assert state["head_name"] == "ministry-transparency.latest"
    assert state["sorafs_cid_hex"] == "ab" * 32
    log = (publisher / "head_updates.log").read_text(encoding="utf-8")
    assert "head_name=ministry-transparency.latest quarter=2026-Q3" in log


def test_release_script_processes_its_own_request(tmp_path: Path) -> None:
    request = queued_request(tmp_path)
    processed = transparency_release.process_head_request(
        request_path=request,
        governance_dir=tmp_path,
        updater_module_path=transparency_release.DEFAULT_HEAD_UPDATER_PATH,
        dry_run=False,
    )
    assert processed == request.parent / "processed" / request.name
    assert (tmp_path / "publisher" / "heads" / "ministry-transparency.latest.json").is_file()


def test_request_without_a_head_name_is_refused(tmp_path: Path) -> None:
    request = queued_request(tmp_path)
    payload = json.loads(request.read_text(encoding="utf-8"))
    del payload["head_name"]
    request.write_text(json.dumps(payload), encoding="utf-8")
    with pytest.raises(ValueError, match="head_name"):
        publisher_head_updater.load_request(request)
    assert publisher_head_updater.main(["--governance-dir", str(tmp_path)]) == 1
