"""Relate the December worker receipts to the tools in this tree."""

import hashlib
import json
import os
from pathlib import Path
import subprocess


ROOT = Path(__file__).resolve().parents[2]
FOLDER = ROOT / "docs/validation/parliament_ballot_resource_bindings_20261222"


def source_delta() -> dict:
    """Bind the current source review to the last frozen codec inventory."""
    validation = Path(__file__).resolve().parents[2] / "docs/validation"
    raw = (validation / "parliament_ballot_resource_bindings_20261226/source-delta.json").read_bytes()
    assert hashlib.sha256(raw).hexdigest() == "270870b87b371bc157045df26b97a3997c538c7b28264664f46b3bebb4d1f3db"
    delta = json.loads(raw)
    previous = (validation / "parliament_ballot_resource_bindings_20261222/codec-scope.json").read_bytes()
    assert delta["previous_update_sha256"] == hashlib.sha256(previous).hexdigest()
    assert delta["production_qualified"] is delta["independent_review"] is False
    assert delta["compiled_correspondence"] is delta["complete_workspace_certificate"] is False
    return delta


def measured_digest(relative: str) -> str:
    """Resolve a measured tool or runtime source after checking its current review.

    The frozen timing receipt and its update name the measured versions. The
    delta names every changed file with its present digest, so a tool that
    changed without a new delta does not match any receipt.
    """
    assert relative.startswith(("scripts/", "crates/")) and ".." not in Path(relative).parts
    current = hashlib.sha256((ROOT / relative).read_bytes()).hexdigest()
    delta = source_delta()
    scope = (FOLDER / "codec-scope.json").read_bytes()
    assert hashlib.sha256(scope).hexdigest() == delta["previous_update_sha256"]
    scope = json.loads(scope)
    changed = {**scope["updated_sha256"], **delta["updated_sha256"]}
    if relative not in changed:
        return current
    assert current == changed[relative]
    frozen = (FOLDER / "model-update.json").read_bytes()
    assert hashlib.sha256(frozen).hexdigest() == scope["previous_update_sha256"]
    cold = (FOLDER / "cold.json").read_bytes()
    assert hashlib.sha256(cold).hexdigest() == json.loads(frozen)["frozen_timing_receipt_sha256"]
    timing = json.loads(cold)
    if relative.startswith("scripts/"):
        measured = {**timing["tool_sha256"], **json.loads(frozen)["updated_sha256"]}[relative]
    else:
        runtime = (FOLDER / "runtime.sha256").read_bytes()
        assert hashlib.sha256(runtime).hexdigest() == timing["runtime_source_list_sha256"]
        measured = dict(reversed(line.split("  ", 1)) for line in runtime.decode().splitlines())[relative]
    assert measured != current
    return measured


def measured_tool_digest(name: str) -> str:
    """Resolve a receipt tool by basename only."""
    assert Path(name).name == name
    return measured_digest("scripts/" + name)


def historical_inputs(monkeypatch, tmp_path: Path, analysis, *, runtime=None) -> None:
    """Stage exact source bytes for the legacy auditors' publication and mutation tests.

    The two changed files are local Git objects from the integrated measurement.
    Never execute code from the archive or substitute a digest. Verify every
    staged file against the authenticated receipt and the current source review.
    """
    raw = (FOLDER / "integrated/worker-replay.json").read_bytes()
    assert hashlib.sha256(raw).hexdigest() == "e1a3ecb5ee02c851744ed507f793e7e455e67e16236be836d571d627ed3b03bc"
    receipt = json.loads(raw)
    target = tmp_path / "measured"
    tools = receipt["tool_sha256"]
    entry = Path(analysis.__file__).name
    files = {"scripts/" + name: digest for name, digest in tools.items()}
    if runtime is not None:
        files.update(runtime.SOURCES)
    for relative, expected in files.items():
        assert measured_digest(relative) == expected
        data = (ROOT / relative).read_bytes()
        if hashlib.sha256(data).hexdigest() != expected:
            data = subprocess.check_output(
                ["git", "--no-replace-objects", "cat-file", "blob", f"{receipt['head']}:{relative}"],
                cwd=ROOT, env={**os.environ, "GIT_NO_LAZY_FETCH": "1", "GIT_ALLOW_PROTOCOL": ""})
            assert hashlib.sha256(data).hexdigest() == expected
        path = target / relative
        path.parent.mkdir(exist_ok=True, parents=True)
        path.write_bytes(data)
    # Later comparison scripts read their own source alongside the frozen tools.
    if entry not in tools:
        (target / "scripts" / entry).write_bytes(Path(analysis.__file__).read_bytes())
    monkeypatch.setattr(analysis, "__file__", str(target / "scripts" / entry))
    if runtime is not None:
        monkeypatch.setattr(runtime, "ROOT", target)
