"""Verify the exact tools behind the December worker receipts across the codec split."""

import hashlib
import json
from pathlib import Path


def measured_tool_digest(name: str) -> str:
    """Recover the measured source only across the two reviewed inventory edits."""
    assert Path(name).name == name
    root = Path(__file__).resolve().parents[2]
    path = root / "scripts" / name
    data = path.read_bytes()
    driver = "check_parliament_ballot_resource_accounting.py"
    schedule = "parliament_ballot_verifier_schedule.py"
    if name in (driver, schedule):
        folder = root / "docs/validation/parliament_ballot_resource_bindings_20261222"
        scope = json.loads((folder / "codec-scope.json").read_bytes())
        assert hashlib.sha256(data).hexdigest() == scope["updated_sha256"]["scripts/" + name]
        if name == driver:
            current = b"00d55ce82d4cc2389017c6dc2700284f02b3276747ebcb51e4c78f648569a4f0"
            measured = b"ed6e4ba1cef4ff51f98f95a7fb3c5c7928f22e964118758b64c0436ec68b718d"
        else:
            current = b"96c89a3f105764d0d266293736d952f4b82c9d95157c59a3ecc0a24fa41e4337"
            measured = b"f31f3f3245dc4d3487670c70d91c4ea961ce02b2b8a67df076659157e0c736b5"
            paths = ["crates/norito_derive/src/lib.rs", *sorted(scope["additional_sha256"])]
            additions = "".join(f'    "{path}",\n' for path in paths).encode()
            assert data.count(additions) == 1
            data = data.replace(additions, b"")
        assert data.count(current) == 1
        data = data.replace(current, measured)
    return hashlib.sha256(data).hexdigest()
