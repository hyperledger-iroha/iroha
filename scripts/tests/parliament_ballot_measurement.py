"""Relate the December worker receipts to the tools in this tree."""

import hashlib
import json
from pathlib import Path


def source_delta() -> dict:
    """Bind the current source review to the last frozen codec inventory."""
    validation = Path(__file__).resolve().parents[2] / "docs/validation"
    raw = (validation / "parliament_ballot_resource_bindings_20261226/source-delta.json").read_bytes()
    assert hashlib.sha256(raw).hexdigest() == "400c66839318e4205ea0b0b54d9d12069b4cae1d6ba0a02032fe07f1c481a7a3"
    delta = json.loads(raw)
    previous = (validation / "parliament_ballot_resource_bindings_20261222/codec-scope.json").read_bytes()
    assert delta["previous_update_sha256"] == hashlib.sha256(previous).hexdigest()
    assert delta["production_qualified"] is delta["independent_review"] is False
    assert delta["compiled_correspondence"] is delta["complete_workspace_certificate"] is False
    return delta


def measured_tool_digest(name: str) -> str:
    """Return the version behind the receipts. A tool that changed since must be named in the source delta.

    The frozen timing receipt and its update name the measured versions. The
    delta names every changed file with its present digest, so a tool that
    changed without a new delta does not match any receipt.
    """
    assert Path(name).name == name
    root = Path(__file__).resolve().parents[2]
    relative = "scripts/" + name
    current = hashlib.sha256((root / relative).read_bytes()).hexdigest()
    folder = root / "docs/validation/parliament_ballot_resource_bindings_20261222"
    scope = json.loads((folder / "codec-scope.json").read_bytes())
    delta = source_delta()
    changed = {**scope["updated_sha256"], **delta["updated_sha256"]}
    if relative not in changed:
        return current
    assert current == changed[relative]
    frozen = (folder / "model-update.json").read_bytes()
    assert hashlib.sha256(frozen).hexdigest() == scope["previous_update_sha256"]
    timed = json.loads((folder / "cold.json").read_bytes())["tool_sha256"]
    measured = {**timed, **json.loads(frozen)["updated_sha256"]}[relative]
    assert measured != current
    return measured
