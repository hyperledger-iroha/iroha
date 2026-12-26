"""Relate the December worker receipts to the tools in this tree."""

import hashlib
import json
from pathlib import Path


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
    if relative not in scope["updated_sha256"]:
        return current
    assert current == scope["updated_sha256"][relative]
    frozen = (folder / "model-update.json").read_bytes()
    assert hashlib.sha256(frozen).hexdigest() == scope["previous_update_sha256"]
    timed = json.loads((folder / "cold.json").read_bytes())["tool_sha256"]
    measured = {**timed, **json.loads(frozen)["updated_sha256"]}[relative]
    assert measured != current
    return measured
