"""Offline Nexus data space and lane planning without native SDK dependencies."""

from __future__ import annotations

import json
import os
import re
import stat
import sys
import unicodedata
from dataclasses import dataclass, field
from pathlib import Path
from tempfile import TemporaryDirectory
from typing import Any, Callable, Dict, Iterable, List, Mapping, Optional
from urllib.parse import urlsplit

__all__ = [
    "RuntimeUpgradeHook",
    "DataspaceSpec",
    "DataspacePlan",
    "DataspaceStatus",
    "default_quorum",
    "normalize_dataspace_hash",
    "compute_dataspace_id",
    "compute_dataspace_manifest_hash",
    "normalize_protected_namespaces",
    "slugify_alias",
    "validate_lane_alias",
    "validate_validator_bindings",
    "plan_dataspace",
    "write_dataspace_plan",
]


@dataclass(frozen=True)
class RuntimeUpgradeHook:
    """Optional governance hook metadata for a native lane manifest."""

    metadata_key: str
    require_metadata: bool = False
    allow: bool = True
    allowed_ids: List[str] = field(default_factory=list)


@dataclass(frozen=True)
class DataspaceSpec:
    """Offline inputs for a data space and one lane bound to it."""

    dataspace_alias: str
    lane_alias: str
    lane_id: int
    governance_module: str
    settlement_handle: str
    validators: List[Mapping[str, Optional[str]]]
    dataspace_id: Optional[int] = None
    dataspace_hash: Optional[str] = None
    dataspace_description: Optional[str] = None
    lane_description: Optional[str] = None
    visibility: str = "public"
    lane_type: str = "default_public"
    storage_profile: str = "full_replica"
    quorum: Optional[int] = None
    protected_namespaces: List[str] = field(default_factory=list)
    metadata: Dict[str, str] = field(default_factory=dict)
    route_instructions: List[str] = field(default_factory=list)
    route_accounts: List[str] = field(default_factory=list)
    runtime_upgrade: Optional[RuntimeUpgradeHook] = None
    manifest_name: Optional[str] = None
    catalog_name: Optional[str] = None
    summary_name: Optional[str] = None


@dataclass(frozen=True)
class DataspacePlan:
    """Local data space catalog, lane governance manifest and review summary."""

    slug: str
    kura_segment: str
    merge_segment: str
    manifest: Mapping[str, Any]
    catalog_snippet: str
    summary: Mapping[str, Any]
    manifest_name: str
    catalog_name: str
    summary_name: str


@dataclass(frozen=True)
class DataspaceStatus:
    """Readiness view derived from Torii status lane governance entries."""

    alias: str
    dataspace_id: int
    lane_id: int
    found: bool
    ready: bool
    manifest_required: bool
    manifest_ready: bool
    sealed: bool
    lane: Mapping[str, Any] = field(default_factory=dict)


def _identifier(value: str, context: str, limit: int = 128) -> str:
    if not isinstance(value, str) or not value or value != value.strip():
        raise ValueError(f"{context} must be non-empty with no surrounding whitespace")
    if len(value.encode("utf-8")) > limit or re.search(r"[\x00-\x1f\x7f-\x9f]", value):
        raise ValueError(f"{context} must contain at most {limit} UTF-8 bytes without controls")
    return value


def _name(value: str, context: str, limit: int = 128) -> str:
    _identifier(value, context, limit)
    if re.search(r"[\s@#$\u061c\u200e\u200f\u202a-\u202e\u2066-\u2069]", value):
        raise ValueError(f"{context} must be a valid name")
    return value


def _toml_string(value: str) -> str:
    if not isinstance(value, str):
        raise ValueError("TOML strings must be text")
    return json.dumps(value, ensure_ascii=False).replace("\x7f", "\\u007f")


def _artifact_name(value: str, context: str) -> str:
    _identifier(value, context, 255)
    if value in {".", ".."} or "/" in value or "\\" in value or Path(value).name != value:
        raise ValueError(f"{context} must be a file name, not a path")
    return value


def validate_lane_alias(alias: str) -> str:
    """Check the case-sensitive registry alias before using it in a file name."""

    return _artifact_name(_identifier(alias, "lane_alias"), "lane_alias")


def _artifact_names(
    manifest: str, catalog: str, summary: str, capability: Optional[str] = None
) -> Dict[str, str]:
    names = {
        "manifest": _artifact_name(manifest, "manifest_name"),
        "catalog": _artifact_name(catalog, "catalog_name"),
    }
    if capability is not None:
        names["capability"] = _artifact_name(capability, "capability_name")
    names["summary"] = _artifact_name(summary, "summary_name")
    if len({unicodedata.normalize("NFC", name).casefold() for name in names.values()}) != len(names):
        raise ValueError("artifact file names must be distinct")
    return names


def slugify_alias(alias: str, lane_id: int) -> str:
    """Match the ASCII slug used by the native lane storage configuration."""

    normalized = re.sub(r"[^A-Za-z0-9]+", "_", alias).strip("_").lower()
    return normalized or f"lane{lane_id}"


def default_quorum(count: int) -> int:
    """Return the exact 2f + 1 quorum for a supported 3f + 1 committee."""

    if type(count) is not int or not 4 <= count <= 31 or (count - 1) % 3:
        raise ValueError("validators must number 3f + 1 with 1 <= f <= 10")
    return 2 * ((count - 1) // 3) + 1


def normalize_protected_namespaces(namespaces: Iterable[str], alias: str) -> List[str]:
    """Use the lane alias when no explicit protected namespace is supplied."""

    if isinstance(namespaces, str):
        raise ValueError("protected_namespaces must be a collection of names")
    entries = sorted({_name(value, "protected namespace") for value in namespaces})
    if len(entries) > 512:
        raise ValueError("at most 512 protected namespaces are supported")
    return entries or [_name(alias, "protected namespace")]


def normalize_dataspace_hash(raw_hash: str) -> str:
    """Normalize a supplied 32-byte data space manifest hash."""

    if not isinstance(raw_hash, str) or not re.fullmatch(r"(?:0x)?[0-9a-fA-F]{64}", raw_hash):
        raise ValueError("dataspace_hash must contain 32 bytes (64 hex chars)")
    return raw_hash.removeprefix("0x").lower()


def compute_dataspace_id(
    *,
    dataspace_id: Optional[int] = None,
    dataspace_hash: Optional[str] = None,
    lane_id: int,
) -> int:
    """Verify an explicit ID against the hash. Only ID zero can omit the hash."""

    if type(lane_id) is not int or not 0 <= lane_id < (1 << 32) - 1:
        raise ValueError("lane_id must be below the exclusive u32 lane_count bound")
    if dataspace_id is not None and (
        type(dataspace_id) is not int or not 0 <= dataspace_id < 1 << 64
    ):
        raise ValueError("dataspace_id must be an unsigned 64-bit integer")
    if dataspace_hash is None:
        if dataspace_id != 0:
            raise ValueError("dataspace_hash is required for non-universal data spaces")
        return 0
    digest = normalize_dataspace_hash(dataspace_hash)
    derived = int.from_bytes(bytes.fromhex(digest[:16]), "little")
    if dataspace_id is not None and dataspace_id != derived:
        raise ValueError("dataspace_id does not match the supplied dataspace_hash")
    return derived


def compute_dataspace_manifest_hash(
    *,
    dataspace_hash: Optional[str] = None,
    dataspace_id: int,
) -> Optional[str]:
    """Return the supplied hash after checking its ID. Never synthesize a hash."""

    compute_dataspace_id(dataspace_id=dataspace_id, dataspace_hash=dataspace_hash, lane_id=0)
    return None if dataspace_hash is None else normalize_dataspace_hash(dataspace_hash)


def validate_validator_bindings(
    entries: List[Mapping[str, Optional[str]]],
) -> List[Dict[str, str]]:
    """Check the native binding shape and source bounds independently of quorum."""

    if not isinstance(entries, list) or len(entries) > 256:
        raise ValueError("validators must be a list of at most 256 validator bindings")
    seen: Dict[str, set[str]] = {"validator": set(), "peer_id": set()}
    bindings = []
    for index, entry in enumerate(entries):
        if not isinstance(entry, Mapping) or set(entry) - {"validator", "peer_id", "torii_url"}:
            raise ValueError(f"validators[{index}] must be a validator and peer_id mapping")
        binding = {}
        for key, identities in seen.items():
            value = _identifier(entry.get(key) or "", f"validators[{index}].{key}", 512)
            if any(ch.isspace() for ch in value):
                raise ValueError(f"{key} must not contain whitespace")
            if "@" in value:
                raise ValueError(f"{key} must be an encoded identity, not an alias")
            if value in identities:
                raise ValueError(f"duplicate {key} in validators")
            identities.add(value)
            binding[key] = value
        url = entry.get("torii_url")
        if url is not None:
            _identifier(url, "torii_url", 4096)
            try:
                parsed = urlsplit(url)
                valid = (
                    parsed.scheme in {"http", "https"}
                    and parsed.hostname
                    and parsed.username is None
                    and parsed.port != 0
                    and url.isascii()
                    and not re.search(r"[\s?#\\]", url)
                )
            except ValueError:
                valid = False
            if not valid:
                raise ValueError("torii_url must be an absolute public HTTP(S) base URL")
            binding["torii_url"] = url
        bindings.append(binding)
    return bindings


def _validate_spec(spec: DataspaceSpec) -> None:
    _identifier(spec.dataspace_alias, "dataspace_alias")
    validate_lane_alias(spec.lane_alias)
    _identifier(spec.governance_module, "governance_module")
    _identifier(spec.settlement_handle, "settlement_handle", 4096)
    _identifier(spec.lane_type, "lane_type", 4096)
    if spec.visibility not in ("public", "restricted"):
        raise ValueError("visibility must be public or restricted")
    if spec.dataspace_alias == "universal" and spec.visibility != "public":
        raise ValueError("universal requires public visibility")
    if spec.storage_profile != "full_replica":
        raise ValueError("only full_replica is supported without privacy commitments")
    for key, value in spec.metadata.items():
        if not isinstance(key, str) or not key or key.strip() != key or not isinstance(value, str):
            raise ValueError("metadata requires nonblank keys and string values")
        if key.startswith(("confidential_", "scheduler.", "settlement.buffer_")) or key in {
            "da_shard_id", "da_manifest_policy", "autoscale.managed", "autoscale.created_height",
            "autoscale.drain_state", "autoscale.committee_v1",
        }:
            raise ValueError(f"metadata key {key!r} is reserved for native lane policy")
    for routes in (spec.route_instructions, spec.route_accounts):
        if not isinstance(routes, list):
            raise ValueError("route matchers must be lists")
        for route in routes:
            _identifier(route, "route matcher", 4096)


def _manifest(
    spec: DataspaceSpec, validators: List[Dict[str, str]], quorum: int
) -> Dict[str, Any]:
    manifest: Dict[str, Any] = {
        "lane": spec.lane_alias,
        "governance": spec.governance_module,
        "version": 1,
        "validators": validators,
        "quorum": quorum,
        "protected_namespaces": normalize_protected_namespaces(
            spec.protected_namespaces, spec.lane_alias
        ),
    }
    if spec.runtime_upgrade is not None:
        hook = spec.runtime_upgrade
        if not isinstance(hook.allow, bool) or not isinstance(hook.require_metadata, bool):
            raise ValueError("runtime_upgrade allow and require_metadata must be booleans")
        manifest["hooks"] = {
            "runtime_upgrade": {
                "allow": hook.allow,
                "require_metadata": hook.require_metadata,
                "metadata_key": _name(hook.metadata_key, "metadata_key", 255),
                "allowed_ids": sorted({_identifier(v, "allowed_ids", 4096) for v in hook.allowed_ids}),
            }
        }
    if len(_json_bytes(manifest)) > 256 * 1024:
        raise ValueError("lane manifest exceeds the 256 KiB source limit")
    return manifest


def _catalog_snippet(
    spec: DataspaceSpec,
    *,
    fault_tolerance: int,
    dataspace_id: int,
    manifest_hash: Optional[str],
) -> str:
    lines: List[str] = [
        "# Offline Nexus catalog snippet from iroha_python.plan_dataspace",
        "",
        "[[nexus.lane_catalog]]",
        f"index = {spec.lane_id}",
        f"alias = {_toml_string(spec.lane_alias)}",
        f"dataspace = {_toml_string(spec.dataspace_alias)}",
    ]
    if spec.lane_description:
        lines.append(f"description = {_toml_string(spec.lane_description)}")
    lines.extend(
        [
            f"visibility = {_toml_string(spec.visibility)}",
            f"lane_type = {_toml_string(spec.lane_type)}",
            f"governance = {_toml_string(spec.governance_module)}",
            f"settlement = {_toml_string(spec.settlement_handle)}",
            f"storage = {_toml_string(spec.storage_profile)}",
        ]
    )
    if spec.metadata:
        lines.append("[nexus.lane_catalog.metadata]")
        for key in sorted(spec.metadata):
            lines.append(f"{_toml_string(key)} = {_toml_string(spec.metadata[key])}")
    lines.extend(
        [
            "",
            "[[nexus.dataspace_catalog]]",
            f"alias = {_toml_string(spec.dataspace_alias)}",
            f"fault_tolerance = {fault_tolerance}",
        ]
    )
    # TOML integers are signed. The hash already defines the entire u64 ID.
    if dataspace_id < 1 << 63:
        lines.append(f"id = {dataspace_id}")
    if manifest_hash is not None:
        lines.append(f"manifest_hash = {_toml_string(manifest_hash)}")
    if spec.dataspace_description:
        lines.append(f"description = {_toml_string(spec.dataspace_description)}")
    lines.append("")
    for instruction in spec.route_instructions:
        lines.extend(
            [
                "[[nexus.routing_policy.rules]]",
                f"lane = {spec.lane_id}",
                f"dataspace = {_toml_string(spec.dataspace_alias)}",
                "[nexus.routing_policy.rules.matcher]",
                f"instruction = {_toml_string(instruction)}",
                "description = "
                f"{_toml_string(f'Route instruction {instruction} to lane {spec.lane_alias}')}",
                "",
            ]
        )
    for account in spec.route_accounts:
        lines.extend(
            [
                "[[nexus.routing_policy.rules]]",
                f"lane = {spec.lane_id}",
                f"dataspace = {_toml_string(spec.dataspace_alias)}",
                "[nexus.routing_policy.rules.matcher]",
                f"account = {_toml_string(account)}",
                "description = "
                f"{_toml_string(f'Route account {account} to lane {spec.lane_alias}')}",
                "",
            ]
        )
    return "\n".join(lines).rstrip() + "\n"


def _json_bytes(value: Mapping[str, Any]) -> bytes:
    return (json.dumps(value, indent=2, sort_keys=True, ensure_ascii=False) + "\n").encode("utf-8")


def plan_dataspace(spec: DataspaceSpec) -> DataspacePlan:
    """Prepare offline data space and lane inputs without changing a node."""

    _validate_spec(spec)
    validators = validate_validator_bindings(spec.validators)
    quorum = default_quorum(len(validators))
    if spec.quorum is not None and (type(spec.quorum) is not int or spec.quorum != quorum):
        raise ValueError(f"quorum must be exactly 2f + 1 ({quorum})")
    fault_tolerance = (len(validators) - 1) // 3
    universal = spec.dataspace_alias == "universal"
    explicit_id = spec.dataspace_id
    if universal and explicit_id is None:
        explicit_id = 0
    dataspace_id = compute_dataspace_id(
        dataspace_id=explicit_id, dataspace_hash=spec.dataspace_hash, lane_id=spec.lane_id
    )
    if universal != (dataspace_id == 0):
        raise ValueError("dataspace_id zero is reserved for the universal alias")
    manifest_hash = compute_dataspace_manifest_hash(
        dataspace_hash=spec.dataspace_hash, dataspace_id=dataspace_id
    )
    slug = slugify_alias(spec.lane_alias, spec.lane_id)
    segment = f"lane_{spec.lane_id:03d}_{slug}"
    registry_name = f"{spec.lane_alias}.manifest.json"
    names = _artifact_names(
        spec.manifest_name if spec.manifest_name is not None else registry_name,
        spec.catalog_name if spec.catalog_name is not None else f"{slug}.catalog.toml",
        spec.summary_name if spec.summary_name is not None else f"{slug}.summary.json",
    )
    manifest = _manifest(spec, validators, quorum)
    summary = {
        "lane_id": spec.lane_id,
        "lane_alias": spec.lane_alias,
        "dataspace_alias": spec.dataspace_alias,
        "dataspace_id": dataspace_id,
        "dataspace_manifest_hash": manifest_hash,
        "fault_tolerance": fault_tolerance,
        "slug": slug,
        "kura_segment": segment,
        "merge_segment": f"{segment}_merge",
        "manifest_path": names["manifest"],
        "registry_manifest_name": registry_name,
        "catalog_snippet_path": names["catalog"],
        "summary_path": names["summary"],
        "governance_module": spec.governance_module,
        "settlement_handle": spec.settlement_handle,
        "visibility": spec.visibility,
        "lane_type": spec.lane_type,
        "storage_profile": spec.storage_profile,
        "validators": validators,
        "quorum": quorum,
        "protected_namespaces": manifest["protected_namespaces"],
        "metadata": dict(spec.metadata),
        "routing": {
            "instructions": list(spec.route_instructions),
            "accounts": list(spec.route_accounts),
        },
        "runtime_upgrade": manifest.get("hooks", {}).get("runtime_upgrade"),
        "next_steps": [
            "Review these offline inputs against the selected node profile and validator identities.",
            "For an existing data space, check its descriptor without adding a duplicate.",
            "Check lane_count exceeds the lane index and review rule ordering in the candidate config.",
            f"Use {registry_name} as the file name in the offline manifest directory.",
            "Validate the selected profile with iroha3d --config <config> --check-config.",
        ],
    }
    return DataspacePlan(
        slug=slug,
        kura_segment=segment,
        merge_segment=f"{segment}_merge",
        manifest=manifest,
        catalog_snippet=_catalog_snippet(
            spec, dataspace_id=dataspace_id, manifest_hash=manifest_hash,
            fault_tolerance=fault_tolerance,
        ),
        summary=summary,
        manifest_name=names["manifest"],
        catalog_name=names["catalog"],
        summary_name=names["summary"],
    )


def write_dataspace_plan(
    plan: DataspacePlan,
    output_dir: str | Path,
    *,
    force: bool = False,
    capability: Optional[tuple[str, Callable[[Path], None]]] = None,
) -> Dict[str, Path]:
    """Stage the plan and optional capability together and publish the summary last.

    The capability pair supplies a file name and an encoder that writes the
    separate Space Directory payload to the supplied temporary path.
    """

    names = _artifact_names(
        plan.manifest_name, plan.catalog_name, plan.summary_name,
        capability[0] if capability is not None else None,
    )
    base = Path(output_dir).expanduser().absolute()
    # macOS temporary directories normally start with /var or /tmp.
    if sys.platform == "darwin" and len(base.parts) > 2 and base.parts[1] in {"var", "tmp"}:
        root = Path("/", base.parts[1])
        if root.is_symlink() and root.resolve() == Path("/private", root.name):
            base = root.resolve().joinpath(*base.parts[2:])
    if any(path.is_symlink() for path in (base, *base.parents)):
        raise ValueError("output directory must not traverse a symlink")
    outputs = {key: base / name for key, name in names.items()}
    previous = {}
    for key, path in outputs.items():
        try:
            info = path.lstat()
        except FileNotFoundError:
            continue
        if not stat.S_ISREG(info.st_mode):
            raise ValueError(f"{path} must be a regular file, never a symlink")
        if not force:
            raise FileExistsError(f"{path} already exists")
        previous[key] = (info.st_dev, info.st_ino)
    if len(set(previous.values())) != len(previous):
        raise ValueError("existing artifact paths must identify distinct files")

    base.mkdir(parents=True, exist_ok=True)
    with TemporaryDirectory(dir=base) as staging:
        stage = Path(staging)
        (stage / "manifest").write_bytes(_json_bytes(plan.manifest))
        (stage / "catalog").write_bytes(plan.catalog_snippet.encode("utf-8"))
        if capability is not None:
            encoded = stage / "capability"
            capability[1](encoded)
            info = encoded.lstat()
            if not stat.S_ISREG(info.st_mode) or not info.st_size:
                raise ValueError("Space Directory encoder produced no regular, nonempty payload")
        (stage / "summary").write_bytes(_json_bytes(plan.summary))

        # Withdraw a previous summary first. Exclusive links cannot truncate an
        # existing inode, including a concurrent writer's file or a hard link.
        backups = {}
        published = []
        try:
            for key in reversed(previous):
                backup = stage / f"{key}.old"
                outputs[key].replace(backup)
                backups[key] = backup
            for key, path in outputs.items():
                os.link(stage / key, path)
                published.append(path)
        except BaseException:
            for path in reversed(published):
                path.unlink()
            for key in reversed(backups):
                backups[key].replace(outputs[key])
            raise
    return outputs
