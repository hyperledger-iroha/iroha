"""Read native lane registry sources with the checkout's offline Python SDK.

Requires Python 3.11+ and no environment variables or native client. A registry
contains validator pools. The data space catalog supplies fault tolerance and
the node selects and authenticates the actual committee.
"""

from __future__ import annotations

import json
import runpy
from pathlib import Path

if __package__:
    from .lane_registry_privacy import summarize_merkle_privacy_commitments
else:
    from lane_registry_privacy import summarize_merkle_privacy_commitments


_PLANNER = runpy.run_path(
    str(Path(__file__).resolve().parents[2] / "python/iroha_python/src/iroha_python/dataspaces.py")
)
_MAX_MANIFEST_BYTES = 256 * 1024  # LANE_MANIFEST_MAX_BYTES_V1
_FIELDS = {
    "lane", "governance", "version", "validators", "quorum",
    "protected_namespaces", "hooks", "privacy_commitments",
}


def _unique_fields(pairs: list[tuple[str, object]]) -> dict:
    fields = {}
    for name, value in pairs:
        if name in fields:
            raise ValueError(f"duplicate manifest field {name!r}")
        fields[name] = value
    return fields


def read_manifest(path: Path) -> tuple[str, bytes, list[dict]]:
    """Validate the native binding shape and retain the original source bytes."""
    with path.open("rb") as source:
        payload = source.read(_MAX_MANIFEST_BYTES + 1)
    if len(payload) > _MAX_MANIFEST_BYTES:
        raise ValueError("lane manifest exceeds the 256 KiB source limit")
    manifest = json.loads(payload.decode("utf-8"), object_pairs_hook=_unique_fields)
    if not isinstance(manifest, dict) or manifest.keys() - _FIELDS:
        raise ValueError(f"{path} must contain a native lane manifest with known fields")
    alias = _PLANNER["validate_lane_alias"](manifest.get("lane"))
    version = manifest.get("version")
    if version is not None and (type(version) is not int or version != 1):
        raise ValueError("unsupported lane manifest version")
    hooks = manifest.get("hooks")
    if hooks is not None:
        if not isinstance(hooks, dict) or hooks.keys() - {"runtime_upgrade"}:
            raise ValueError("only the runtime_upgrade governance hook is supported")
        if "runtime_upgrade" in hooks:
            upgrade = hooks["runtime_upgrade"]
            if not isinstance(upgrade, dict) or upgrade.keys() - {
                "allow", "require_metadata", "metadata_key", "allowed_ids",
            }:
                raise ValueError("invalid runtime_upgrade governance hook")
    validators = manifest.get("validators")
    if validators is None:
        validators = []
    _PLANNER["validate_validator_bindings"](validators)
    # NativeLaneManifestV1 has an optional governance quorum and no catalog f.
    # The registry may contain a larger eligible pool than a selected committee.
    quorum = manifest.get("quorum")
    if quorum is not None and (type(quorum) is not int or not 1 <= quorum <= len(validators)):
        raise ValueError("quorum must be between 1 and the number of validators")
    return alias, payload, summarize_merkle_privacy_commitments(manifest)
