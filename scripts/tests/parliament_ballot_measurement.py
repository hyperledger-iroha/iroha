"""Relate the December worker receipts to the tools in this tree."""

import hashlib
import json
from pathlib import Path

SUPERSEDED = ("check_parliament_ballot_resource_accounting.py", "parliament_ballot_verifier_schedule.py")


def measured_tool_digest(name: str) -> str:
    """Return the version behind the receipts, accepting only the two reviewed inventory edits.

    The frozen timing receipt and source delta name the measured version. The
    current version must be the one that the later codec delta records.
    """
    assert Path(name).name == name
    root = Path(__file__).resolve().parents[2]
    relative = "scripts/" + name
    current = hashlib.sha256((root / relative).read_bytes()).hexdigest()
    if name not in SUPERSEDED:
        return current
    folder = root / "docs/validation/parliament_ballot_resource_bindings_20261222"
    scope = json.loads((folder / "codec-scope.json").read_bytes())
    assert current == scope["updated_sha256"][relative]
    frozen = (folder / "model-update.json").read_bytes()
    assert hashlib.sha256(frozen).hexdigest() == scope["previous_update_sha256"]
    timed = json.loads((folder / "cold.json").read_bytes())["tool_sha256"]
    measured = {**timed, **json.loads(frozen)["updated_sha256"]}[relative]
    assert measured != current
    return measured
